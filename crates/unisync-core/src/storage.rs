mod replication;
mod remote_control;
pub(crate) use replication::ReplicaAudience;
pub(crate) mod transfers;

use crate::clock::now_unix_ms;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};
use thiserror::Error;
use unisync_protocol::{
    CircleAction, CircleSnapshot, DeviceId, DeviceProfile, HlcTimestamp, PasteMutation,
    PasteRecord, PasteType, PlatformKind, ReplicaState, SharingScope, SmartLens, SpaceId,
};
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("clipboard revision was already evicted")]
    ReplicaEvicted,
    #[error("replication rejected: {0}")]
    Replication(String),
    #[error("{field} exceeds the {limit}-byte sync limit")]
    MutationTooLarge { field: &'static str, limit: usize },
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("CBOR serialization error: {0}")]
    Cbor(String),
    #[error("invalid data in database: {0}")]
    Corrupt(String),
    #[error("unsafe file path: {0}")]
    UnsafePath(String),
    #[error("invalid pagination cursor: {0}")]
    InvalidCursor(String),
}

/// Durable background task persisted in SQLite so crashes never orphan deletes or sync pushes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskKind {
    SyncPushPaste { item_id: Uuid },
    SyncPushMutation { item_id: Uuid, mutation: PasteMutation },
    RelayUploadEnvelope { item_id: Uuid },
    DeferredDelete { item_id: Uuid, local_only: bool },
    BlobGc,
}

#[derive(Debug, Clone)]
pub struct DurableTask {
    pub id: i64,
    pub kind: TaskKind,
    pub attempts: u32,
    pub next_run_at_ms: u64,
}

#[derive(Debug, Clone, Default)]
pub struct SearchFilter {
    pub query: Option<String>,
    pub tag: Option<String>,
    pub paste_type: Option<PasteType>,
    pub smart_lens: Option<SmartLens>,
    pub active_otp_only: bool,
    pub pinned_only: bool,
    pub limit: u32,
    pub offset: u32,
}

/// Ordering policy for clipboard history queries (`CD-14`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    /// Main Split default: pinned items first, then reverse chronological.
    #[default]
    PinnedFirst,
    /// Quick Shelf / Copied Stack: index-backed reverse chronological with active unexpired OTP
    /// promoted to Slot 1 (`index 0`) when `offset == 0`.
    ChronologicalOnly,
}

/// Canonical UI clip kind filter mapped directly to SQLite `primary_type` + `is_code_snippet`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipKindFilter {
    Text,
    Code,
    Rich,
    Url,
    Image,
    File,
    Color,
}

impl ClipKindFilter {
    pub fn from_str_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "text" => Some(Self::Text),
            "code" => Some(Self::Code),
            "rich" => Some(Self::Rich),
            "url" => Some(Self::Url),
            "image" => Some(Self::Image),
            "file" => Some(Self::File),
            "color" => Some(Self::Color),
            _ => None,
        }
    }

    pub fn matches_record(self, record: &PasteRecord) -> bool {
        match self {
            Self::Text => record.primary_type == PasteType::Text && !record.is_code_snippet,
            Self::Code => record.primary_type == PasteType::Text && record.is_code_snippet,
            Self::Rich => matches!(record.primary_type, PasteType::Html | PasteType::Rtf),
            Self::Url => record.primary_type == PasteType::Url,
            Self::Image => record.primary_type == PasteType::Image,
            Self::File => record.primary_type == PasteType::File,
            Self::Color => record.primary_type == PasteType::Color,
        }
    }
}

/// Extended search filter adding Quick Shelf Device Tab scoping, UniSync Spaces filtering,
/// SQL-native `ClipKindFilter`, and `SortOrder` while keeping [`SearchFilter`]'s 8 public fields
/// 100% backward compatible.
#[derive(Debug, Clone, Default)]
pub struct ShelfSearchFilter {
    pub query: Option<String>,
    pub tag: Option<String>,
    pub paste_type: Option<PasteType>,
    pub clip_kind: Option<ClipKindFilter>,
    pub smart_lens: Option<SmartLens>,
    pub active_otp_only: bool,
    pub pinned_only: bool,
    pub limit: u32,
    pub offset: u32,
    pub origin_device_id: Option<DeviceId>,
    pub space_id: Option<SpaceId>,
    pub sort_order: SortOrder,
}

pub type ExtendedSearchFilter = ShelfSearchFilter;

const HISTORY_CURSOR_VERSION: u8 = 2;
const MAX_ENCODED_CURSOR_LEN: usize = 512;

/// Keyset pagination cursor for deterministic clipboard history paging.
///
/// Encodes as an opaque base64url (no padding) JSON token so callers never construct cursors
/// manually or mix cursors across incompatible [`SortOrder`]s.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryCursor {
    pub v: u8,
    pub sort_order: SortOrder,
    pub is_pinned: bool,
    pub copied_phys_ms: u64,
    pub copied_logical: u32,
    pub id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promoted_otp_id: Option<Uuid>,
}

impl HistoryCursor {
    pub fn from_record(
        record: &PasteRecord,
        sort_order: SortOrder,
        promoted_otp_id: Option<Uuid>,
    ) -> Self {
        Self {
            v: HISTORY_CURSOR_VERSION,
            sort_order,
            is_pinned: record.is_pinned,
            copied_phys_ms: record.last_copied_hlc().physical_ms,
            copied_logical: record.last_copied_hlc().logical,
            id: record.id,
            promoted_otp_id,
        }
    }

    /// Creates a top-of-stream cursor carrying only `promoted_otp_id` (used when `limit == 1`
    /// and CD-14 promoted an older active OTP ahead of the newest chronological clip).
    pub(crate) fn top_excluding_otp(promoted_otp_id: Uuid) -> Self {
        Self {
            v: HISTORY_CURSOR_VERSION,
            sort_order: SortOrder::ChronologicalOnly,
            is_pinned: true,
            copied_phys_ms: i64::MAX as u64,
            copied_logical: u32::MAX,
            id: Uuid::max(),
            promoted_otp_id: Some(promoted_otp_id),
        }
    }

    pub fn encode(&self) -> String {
        let json = serde_json::to_vec(self).expect("HistoryCursor JSON serialization cannot fail");
        URL_SAFE_NO_PAD.encode(json)
    }

    pub fn decode(raw: &str) -> Result<Self, StorageError> {
        if raw.is_empty() || raw.len() > MAX_ENCODED_CURSOR_LEN {
            return Err(StorageError::InvalidCursor(
                "cursor is empty or exceeds maximum length".into(),
            ));
        }
        if raw.bytes().any(|b| b.is_ascii_whitespace() || b == b'=') {
            return Err(StorageError::InvalidCursor(
                "cursor must be unpadded base64url".into(),
            ));
        }
        let bytes = URL_SAFE_NO_PAD
            .decode(raw)
            .map_err(|e| StorageError::InvalidCursor(format!("invalid base64url cursor: {e}")))?;
        let cursor: Self = serde_json::from_slice(&bytes)
            .map_err(|e| StorageError::InvalidCursor(format!("invalid cursor payload: {e}")))?;
        cursor.validate()?;
        Ok(cursor)
    }

    pub fn validate(&self) -> Result<(), StorageError> {
        if self.v != HISTORY_CURSOR_VERSION {
            return Err(StorageError::InvalidCursor(format!(
                "unsupported cursor version {}",
                self.v
            )));
        }
        if self.copied_phys_ms > i64::MAX as u64 {
            return Err(StorageError::InvalidCursor(
                "cursor timestamp out of range".into(),
            ));
        }
        Ok(())
    }

    pub fn validate_for_sort_order(&self, expected: SortOrder) -> Result<(), StorageError> {
        self.validate()?;
        if self.sort_order != expected {
            return Err(StorageError::InvalidCursor(format!(
                "cursor sort_order {:?} does not match query sort_order {:?}",
                self.sort_order, expected
            )));
        }
        Ok(())
    }

    /// Returns true if `record` sorts strictly after `self` in the canonical descending order
    /// (and is not already emitted via `promoted_otp_id`).
    pub fn allows_record(&self, record: &PasteRecord) -> bool {
        if self.promoted_otp_id == Some(record.id) {
            return false;
        }
        match self.sort_order {
            SortOrder::PinnedFirst => (
                record.is_pinned,
                record.last_copied_hlc().physical_ms,
                record.last_copied_hlc().logical,
                record.id,
            ) < (
                self.is_pinned,
                self.copied_phys_ms,
                self.copied_logical,
                self.id,
            ),
            SortOrder::ChronologicalOnly => (
                record.last_copied_hlc().physical_ms,
                record.last_copied_hlc().logical,
                record.id,
            ) < (self.copied_phys_ms, self.copied_logical, self.id),
        }
    }
}

/// `(device, matching items, matching pinned items)`.
pub type DeviceSearchCount = (DeviceId, usize, usize);

/// Paginated clipboard history page returned by [`Storage::search_items_page`] and
/// `UniSyncEngine::search_page`.
#[derive(Debug, Clone)]
pub struct HistoryPage {
    pub items: Vec<PasteRecord>,
    pub next_cursor: Option<HistoryCursor>,
    pub has_more: bool,
    pub total_count: Option<usize>,
}

/// Canonical total-order comparator matching SQLite's `ORDER BY` for both `SortOrder` variants:
/// - `PinnedFirst`: `(is_pinned DESC, copied_phys_ms DESC, copied_logical DESC, id DESC)`
/// - `ChronologicalOnly`: `(copied_phys_ms DESC, copied_logical DESC, id DESC)`
pub fn compare_paste_records(
    a: &PasteRecord,
    b: &PasteRecord,
    sort_order: SortOrder,
) -> std::cmp::Ordering {
    match sort_order {
        SortOrder::PinnedFirst => b
            .is_pinned
            .cmp(&a.is_pinned)
            .then_with(|| b.last_copied_hlc().physical_ms.cmp(&a.last_copied_hlc().physical_ms))
            .then_with(|| b.last_copied_hlc().logical.cmp(&a.last_copied_hlc().logical))
            .then_with(|| b.id.cmp(&a.id)),
        SortOrder::ChronologicalOnly => b
            .last_copied_hlc()
            .physical_ms
            .cmp(&a.last_copied_hlc().physical_ms)
            .then_with(|| b.last_copied_hlc().logical.cmp(&a.last_copied_hlc().logical))
            .then_with(|| b.id.cmp(&a.id)),
    }
}

impl From<SearchFilter> for ShelfSearchFilter {
    fn from(f: SearchFilter) -> Self {
        Self {
            query: f.query,
            tag: f.tag,
            paste_type: f.paste_type,
            clip_kind: None,
            smart_lens: f.smart_lens,
            active_otp_only: f.active_otp_only,
            pinned_only: f.pinned_only,
            limit: f.limit,
            offset: f.offset,
            origin_device_id: None,
            space_id: None,
            sort_order: SortOrder::PinnedFirst,
        }
    }
}

impl From<&SearchFilter> for ShelfSearchFilter {
    fn from(f: &SearchFilter) -> Self {
        Self {
            query: f.query.clone(),
            tag: f.tag.clone(),
            paste_type: f.paste_type,
            clip_kind: None,
            smart_lens: f.smart_lens,
            active_otp_only: f.active_otp_only,
            pinned_only: f.pinned_only,
            limit: f.limit,
            offset: f.offset,
            origin_device_id: None,
            space_id: None,
            sort_order: SortOrder::PinnedFirst,
        }
    }
}

impl SearchFilter {
    pub fn into_extended(self) -> ShelfSearchFilter {
        ShelfSearchFilter::from(self)
    }

    pub fn with_origin_device(self, device_id: DeviceId) -> ShelfSearchFilter {
        self.into_extended().with_origin_device(device_id)
    }

    pub fn with_space(self, space_id: SpaceId) -> ShelfSearchFilter {
        self.into_extended().with_space(space_id)
    }

    pub fn with_sort_order(self, sort_order: SortOrder) -> ShelfSearchFilter {
        self.into_extended().with_sort_order(sort_order)
    }
}

impl ShelfSearchFilter {
    pub fn with_origin_device(mut self, device_id: DeviceId) -> Self {
        self.origin_device_id = Some(device_id);
        self
    }

    pub fn with_space(mut self, space_id: SpaceId) -> Self {
        self.space_id = Some(space_id);
        self
    }

    pub fn with_sort_order(mut self, sort_order: SortOrder) -> Self {
        self.sort_order = sort_order;
        self
    }

    pub fn with_query(mut self, query: impl Into<String>) -> Self {
        self.query = Some(query.into());
        self
    }

    pub fn with_tag(mut self, tag: impl Into<String>) -> Self {
        self.tag = Some(tag.into());
        self
    }

    pub fn with_paste_type(mut self, paste_type: PasteType) -> Self {
        self.paste_type = Some(paste_type);
        self
    }

    pub fn with_clip_kind(mut self, clip_kind: ClipKindFilter) -> Self {
        self.clip_kind = Some(clip_kind);
        self
    }

    /// Returns true if this filter requires Rust-side CBOR entity classification (`Notes`,
    /// `WebContacts`, or `DevDesign` Smart Lens) rather than pure SQLite predicates.
    pub fn uses_post_filter_lens(&self) -> bool {
        matches!(
            self.smart_lens,
            Some(SmartLens::Notes | SmartLens::WebContacts | SmartLens::DevDesign)
        )
    }

    pub fn with_smart_lens(mut self, smart_lens: SmartLens) -> Self {
        self.smart_lens = Some(smart_lens);
        self
    }

    pub fn with_active_otp_only(mut self, active_otp_only: bool) -> Self {
        self.active_otp_only = active_otp_only;
        self
    }

    pub fn with_pinned_only(mut self, pinned_only: bool) -> Self {
        self.pinned_only = pinned_only;
        self
    }

    pub fn with_limit(mut self, limit: u32) -> Self {
        self.limit = limit;
        self
    }

    pub fn with_offset(mut self, offset: u32) -> Self {
        self.offset = offset;
        self
    }
}

/// Local-only Quick Shelf device tab customization (`device_tab_prefs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceTabPref {
    pub device_id: DeviceId,
    pub local_alias: Option<String>,
    /// Optional hardware identity palette slot (`0..=7`).
    pub color_slot: Option<u8>,
    pub is_pinned_tab: bool,
    pub pin_order: Option<u8>,
    pub updated_at_ms: u64,
}

/// Historical device metadata cached from `CircleSnapshot.epoch_chain` (`device_directory_cache`)
/// so revoked/archived devices never degrade to raw hex IDs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceDirectoryEntry {
    pub device_id: DeviceId,
    pub last_known_name: String,
    pub platform: PlatformKind,
    pub is_revoked: bool,
    pub revoked_at_ms: Option<u64>,
    pub last_seen_ms: Option<u64>,
}

/// Persisted Space auto-routing rule (`space_routing_rules`), shared directly with [`crate::spaces::SpaceRoutingRule`].
pub type SpaceRoutingRuleRow = crate::spaces::SpaceRoutingRule;

/// Index-only per-device activity summary for Quick Shelf tab scoring (`swarm-01` §6.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceActivityRow {
    pub device_id: DeviceId,
    pub total_clips: usize,
    pub clips_24h: usize,
    pub last_clip_ms: u64,
    pub has_active_otp: bool,
}

/// Summary counts of active (non-deleted, non-expired) clipboard history.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StorageCountSummary {
    pub total: usize,
    pub pinned: usize,
    pub active_otps: usize,
    pub by_type: HashMap<PasteType, usize>,
    pub by_smart_lens: HashMap<SmartLens, usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InsertOutcome {
    Inserted(PasteRecord),
    ReplacedScreenshot(PasteRecord, PasteMutation),
    PromotedExisting(PasteRecord),
    SuppressedDuplicateImage,
    SuppressedDuplicateFile,
    SuppressedRemoteEcho,
    IgnoredOlderThanExisting,
}

const FILE_BURST_DUP_WINDOW_MS: u64 = 5_000;
const CONTENT_DEDUP_WINDOW_MS: u64 = 86_400_000;
/// Grace period (120 s) during which deleted items keep their blobs & staged cache intact
/// so the 60 s Undo window can restore items losslessly even if GC runs mid-window.
pub const UNDO_GRACE_MS: u64 = 120_000;

pub(crate) struct GcOutcome {
    pub orphaned: Vec<[u8; 32]>,
    pub expired: Vec<(Uuid, bool)>,
}

/// Thread-safe, SQLCipher-encrypted SQLite storage engine with FTS5 search,
/// CRDT mutation reconciliation, durable task queue, and automatic retention GC.
pub struct Storage {
    conn: Mutex<Connection>,
    membership_revision: AtomicU64,
    media_capture_budget: AtomicU64,
    clipboard_usage: Mutex<ClipboardUsage>,
}

#[derive(Default)]
struct ClipboardUsage {
    current: Option<Uuid>,
    generation: u64,
    readers: HashMap<ClipboardReadTarget, usize>,
}

#[derive(Clone, Copy)]
pub(crate) struct ClipboardImageCapture {
    previous: Option<Uuid>,
    generation: u64,
}

impl ClipboardUsage {
    fn note_current(&mut self, id: Uuid) {
        self.current = Some(id);
        self.generation = self.generation.wrapping_add(1);
    }

    fn finish_image_capture(&mut self, capture: ClipboardImageCapture, id: Uuid) {
        if self.generation == capture.generation {
            self.note_current(id);
        }
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(crate) enum ClipboardReadTarget {
    Item(Uuid),
    Sharing(Uuid),
    Blob([u8; 32]),
}

pub(crate) struct ClipboardRead {
    storage: Arc<Storage>,
    target: ClipboardReadTarget,
}

impl Drop for ClipboardRead {
    fn drop(&mut self) {
        let mut clipboard = self.storage.clipboard_usage.lock().expect("clipboard usage lock");
        if let Some(readers) = clipboard.readers.get_mut(&self.target) {
            *readers -= 1;
            if *readers == 0 {
                clipboard.readers.remove(&self.target);
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct PasteSideIndex<'a> {
    pub manifest_hashes: &'a [[u8; 32]],
    pub component_sources: &'a [([u8; 32], PathBuf)],
    pub stored_media_bytes: Option<u64>,
    pub clipboard_image_capture: Option<ClipboardImageCapture>,
    pub previous_screenshot: Option<Uuid>,
    /// A delayed screenshot superseded by a more recent clipboard action.
    pub history_only: bool,
    pub team_only: bool,
}

pub(crate) struct BackupRestoreRow {
    pub source_id: Uuid,
    pub record: PasteRecord,
    pub space: SpaceId,
    pub scope: SharingScope,
    pub hashes: Vec<[u8; 32]>,
    pub legacy: bool,
}

fn write_side_index(
    tx: &rusqlite::Transaction<'_>,
    item_id: Uuid,
    extra: &PasteSideIndex<'_>,
) -> Result<(), StorageError> {
    let id_str = item_id.to_string();
    if extra.team_only {
        tx.execute("INSERT INTO team_staged_clips (item_id) VALUES (?1)", [&id_str])?;
    }
    if let Some(bytes) = extra.stored_media_bytes {
        tx.execute("INSERT OR REPLACE INTO clipboard_media_size VALUES (?1, ?2)",
            params![&id_str, bytes.min(i64::MAX as u64) as i64])?;
    }
    if !extra.manifest_hashes.is_empty() {
        let mut stmt = tx.prepare("INSERT OR IGNORE INTO manifest_hashes VALUES (?1, ?2)")?;
        for hash in extra.manifest_hashes {
            stmt.execute(params![&id_str, hash.as_slice()])?;
        }
    }
    if !extra.component_sources.is_empty() {
        let mut stmt =
            tx.prepare("INSERT OR IGNORE INTO component_sources VALUES (?1, ?2, ?3)")?;
        for (hash, path) in extra.component_sources {
            stmt.execute(params![&id_str, hash.as_slice(), path.to_string_lossy()])?;
        }
    }
    Ok(())
}

/// Serializes SQLCipher `Connection::open` + `PRAGMA key` + initial `sqlite_master` verification
/// across threads so concurrent first-open calls cannot race inside libtomcrypt's process-global
/// cipher/hash/PRNG registration (`sqlcipher_extra_init` / `sqlcipher_ltc_activate`).
#[cfg(feature = "sqlcipher")]
static SQLCIPHER_OPEN_LOCK: Mutex<()> = Mutex::new(());

impl Storage {
    /// Opens or creates the database at `path`, applying SQLCipher encryption with `master_key`
    /// when compiled with the default `sqlcipher` feature.
    pub fn open(path: impl AsRef<Path>, master_key: &[u8; 32]) -> Result<Self, StorageError> {
        if let Some(parent) = path.as_ref().parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        Self::open_and_key(|| Connection::open(path.as_ref()), master_key)
    }

    /// Opens an in-memory encrypted database (for fast unit/E2E tests).
    pub fn open_in_memory(master_key: &[u8; 32]) -> Result<Self, StorageError> {
        Self::open_and_key(Connection::open_in_memory, master_key)
    }

    fn open_and_key<F>(open_fn: F, master_key: &[u8; 32]) -> Result<Self, StorageError>
    where
        F: FnOnce() -> rusqlite::Result<Connection>,
    {
        let conn = {
            #[cfg(feature = "sqlcipher")]
            let _guard = SQLCIPHER_OPEN_LOCK
                .lock()
                .unwrap_or_else(|e| e.into_inner());

            #[cfg(feature = "sqlcipher")]
            unisync_sqlcipher::init();

            let conn = open_fn()?;

            #[cfg(feature = "sqlcipher")]
            {
                use zeroize::Zeroizing;
                let hex_key = Zeroizing::new(hex::encode(master_key));
                let pragma_val = Zeroizing::new(format!("x'{}'", *hex_key));
                conn.pragma_update(None, "key", pragma_val.as_str())?;
                // Force immediate key verification on existing DBs while libtomcrypt init lock is held
                let _: i64 =
                    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))?;
            }
            #[cfg(not(feature = "sqlcipher"))]
            let _ = master_key;

            conn
        };

        Self::init_schema(conn)
    }

    fn init_schema(conn: Connection) -> Result<Self, StorageError> {
        const SCHEMA_VERSION: u32 = 1;
        let version: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(StorageError::Replication(format!(
                "clipboard database version {version} requires a newer UniSync build"
            )));
        }
        conn.create_scalar_function("clipboard_lens", 1, rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC, |ctx| {
            let raw: Vec<u8> = ctx.get(0)?;
            Ok(ciborium::from_reader::<PasteRecord, _>(raw.as_slice()).ok()
                .map(|record| crate::smart::classify_smart_lens(&record).as_str()))
        })?;

        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;
            PRAGMA busy_timeout = 10000;

            CREATE TABLE IF NOT EXISTS paste_items (
                id TEXT PRIMARY KEY,
                origin_device_id TEXT NOT NULL,
                created_phys_ms INTEGER NOT NULL,
                created_logical INTEGER NOT NULL,
                created_node_id TEXT NOT NULL,
                updated_phys_ms INTEGER NOT NULL,
                updated_logical INTEGER NOT NULL,
                updated_node_id TEXT NOT NULL,
                primary_type INTEGER NOT NULL,
                content_hash BLOB NOT NULL,
                source_app_id TEXT,
                source_app_name TEXT,
                is_code_snippet INTEGER NOT NULL DEFAULT 0,
                is_pinned INTEGER NOT NULL DEFAULT 0,
                is_deleted INTEGER NOT NULL DEFAULT 0,
                local_only_deleted INTEGER NOT NULL DEFAULT 0,
                deleted_at_ms INTEGER,
                total_size_bytes INTEGER NOT NULL DEFAULT 0,
                expires_at_ms INTEGER,
                is_otp INTEGER NOT NULL DEFAULT 0,
                otp_normalized_code TEXT,
                space_id INTEGER NOT NULL DEFAULT 0,
                is_bridged INTEGER NOT NULL DEFAULT 0,
                received_bridge INTEGER NOT NULL DEFAULT 0,
                record_cbor BLOB NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_paste_updated
                ON paste_items (is_deleted, local_only_deleted, is_pinned DESC, updated_phys_ms DESC, updated_logical DESC, id DESC);

            CREATE INDEX IF NOT EXISTS idx_paste_dedup
                ON paste_items (content_hash, primary_type, created_phys_ms DESC);

            CREATE INDEX IF NOT EXISTS idx_paste_origin_hlc
                ON paste_items (origin_device_id, updated_phys_ms, updated_logical);

            CREATE INDEX IF NOT EXISTS idx_paste_expires
                ON paste_items (expires_at_ms) WHERE expires_at_ms IS NOT NULL;

            -- Descriptions belong to the local clipboard, never the shareable PasteRecord.
            CREATE TABLE IF NOT EXISTS clipboard_descriptions (
                item_id TEXT PRIMARY KEY REFERENCES paste_items(id) ON DELETE CASCADE,
                description TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS backup_restore_sources (
                source_id TEXT NOT NULL,
                content_hash BLOB NOT NULL,
                space_id INTEGER NOT NULL,
                scope INTEGER NOT NULL,
                restored_id TEXT NOT NULL REFERENCES paste_items(id) ON DELETE CASCADE,
                PRIMARY KEY(source_id, content_hash, space_id, scope)
            );
            CREATE INDEX IF NOT EXISTS idx_backup_restored_item ON backup_restore_sources(restored_id);
            -- Team review items are visible in local history but are not clipboard events.
            CREATE TABLE IF NOT EXISTS team_staged_clips (
                item_id TEXT NOT NULL PRIMARY KEY REFERENCES paste_items(id) ON DELETE CASCADE
            );
            CREATE TABLE IF NOT EXISTS clipboard_media_size (
                item_id TEXT PRIMARY KEY REFERENCES paste_items(id) ON DELETE CASCADE,
                stored_bytes INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS paste_representations (
                item_id TEXT NOT NULL REFERENCES paste_items(id) ON DELETE CASCADE,
                rep_index INTEGER NOT NULL,
                rep_type INTEGER NOT NULL,
                mime_type TEXT NOT NULL,
                blob_hash BLOB,
                local_ref_path TEXT,
                size_bytes INTEGER NOT NULL,
                PRIMARY KEY (item_id, rep_index)
            );

            CREATE INDEX IF NOT EXISTS idx_rep_blob_hash ON paste_representations(blob_hash);

            CREATE TABLE IF NOT EXISTS component_sources (
                item_id TEXT NOT NULL REFERENCES paste_items(id) ON DELETE CASCADE,
                hash BLOB NOT NULL,
                path TEXT NOT NULL,
                PRIMARY KEY (item_id, hash, path)
            );
            CREATE INDEX IF NOT EXISTS idx_component_hash ON component_sources(hash);
            CREATE INDEX IF NOT EXISTS idx_component_path ON component_sources(path);

            CREATE TABLE IF NOT EXISTS manifest_hashes (
                item_id TEXT NOT NULL REFERENCES paste_items(id) ON DELETE CASCADE,
                blob_hash BLOB NOT NULL,
                PRIMARY KEY (item_id, blob_hash)
            );
            CREATE INDEX IF NOT EXISTS idx_manifest_hash ON manifest_hashes(blob_hash);
            CREATE VIEW IF NOT EXISTS item_blob_hashes AS
                SELECT item_id, blob_hash FROM paste_representations WHERE blob_hash IS NOT NULL
                UNION ALL SELECT item_id, blob_hash FROM manifest_hashes;

            CREATE TABLE IF NOT EXISTS item_tags (
                item_id TEXT NOT NULL REFERENCES paste_items(id) ON DELETE CASCADE,
                tag TEXT NOT NULL,
                PRIMARY KEY (item_id, tag)
            );

            CREATE INDEX IF NOT EXISTS idx_item_tags_tag ON item_tags(tag);

            CREATE VIRTUAL TABLE IF NOT EXISTS paste_fts USING fts5(
                item_id UNINDEXED,
                search_text,
                tags_text,
                source_app
            );

            CREATE TABLE IF NOT EXISTS circle_state (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                circle_id TEXT NOT NULL,
                epoch INTEGER NOT NULL,
                snapshot_cbor BLOB NOT NULL
            );

            -- Device-local only. Never serialized into a Circle snapshot, backup or replica.
            CREATE TABLE IF NOT EXISTS remote_peers (
                local_id TEXT NOT NULL,
                peer_id TEXT PRIMARY KEY,
                circle_id TEXT NOT NULL,
                grant_json TEXT,
                snapshot_json TEXT
            );

            CREATE TABLE IF NOT EXISTS peer_cursors (
                origin_device_id TEXT PRIMARY KEY,
                max_phys_ms INTEGER NOT NULL,
                max_logical INTEGER NOT NULL,
                max_node_id TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS durable_tasks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                status TEXT NOT NULL,
                payload_cbor BLOB NOT NULL,
                attempts INTEGER NOT NULL DEFAULT 0,
                next_run_at_ms INTEGER NOT NULL,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_tasks_due
                ON durable_tasks (status, next_run_at_ms);

            CREATE TABLE IF NOT EXISTS replica_state (
                item_id TEXT PRIMARY KEY,
                circle_id TEXT NOT NULL,
                scope INTEGER NOT NULL,
                digest BLOB NOT NULL,
                state_cbor BLOB NOT NULL
            );
            CREATE TABLE IF NOT EXISTS replica_evictions (
                item_id TEXT PRIMARY KEY
            );
            CREATE TABLE IF NOT EXISTS replica_ack (
                peer_id TEXT NOT NULL,
                item_id TEXT NOT NULL,
                digest BLOB NOT NULL,
                PRIMARY KEY(peer_id, item_id)
            );
            CREATE TABLE IF NOT EXISTS replica_pending (
                item_id TEXT NOT NULL,
                field INTEGER NOT NULL,
                mutation_cbor BLOB NOT NULL,
                PRIMARY KEY(item_id, field)
            );
            CREATE TABLE IF NOT EXISTS replica_pending_senders (
                item_id TEXT NOT NULL,
                field INTEGER NOT NULL,
                platform INTEGER NOT NULL,
                PRIMARY KEY(item_id, field),
                FOREIGN KEY (item_id, field) REFERENCES replica_pending(item_id, field) ON DELETE CASCADE
            );
            CREATE TABLE IF NOT EXISTS replica_live_offer (
                peer_id TEXT NOT NULL,
                item_id TEXT NOT NULL,
                capture_id TEXT NOT NULL,
                expires_ms INTEGER NOT NULL,
                next_attempt_ms INTEGER NOT NULL,
                attempts INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY(peer_id, item_id)
            );
            CREATE INDEX IF NOT EXISTS idx_live_offer_item ON replica_live_offer(item_id);
            CREATE TABLE IF NOT EXISTS replica_live_receipt (
                circle_id TEXT NOT NULL,
                origin_id TEXT NOT NULL,
                capture_cbor BLOB NOT NULL,
                PRIMARY KEY(circle_id, origin_id)
            );
            CREATE TABLE IF NOT EXISTS browser_relay_offer (
                item_id TEXT PRIMARY KEY,
                capture_id TEXT NOT NULL,
                relay_key TEXT NOT NULL,
                next_attempt_ms INTEGER NOT NULL,
                expires_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS legacy_blob_item (
                item_id TEXT PRIMARY KEY,
                circle_id TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS legacy_blob_peer (
                circle_id TEXT NOT NULL,
                peer_id TEXT NOT NULL,
                PRIMARY KEY(circle_id, peer_id)
            );
            CREATE TABLE IF NOT EXISTS mailbox_upload (
                route TEXT NOT NULL,
                item_id TEXT NOT NULL,
                digest BLOB NOT NULL,
                sent_at INTEGER NOT NULL,
                PRIMARY KEY(route, item_id)
            );
            CREATE TABLE IF NOT EXISTS mailbox_checkpoint (
                route TEXT PRIMARY KEY,
                sequence INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS kv_config (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS clipboard_downloads (
                item_id TEXT PRIMARY KEY REFERENCES paste_items(id) ON DELETE CASCADE,
                next_attempt_ms INTEGER,
                attempts INTEGER NOT NULL DEFAULT 0,
                kept_offline INTEGER NOT NULL DEFAULT 0,
                cached_bytes INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS device_tab_prefs (
                device_id TEXT PRIMARY KEY,
                local_alias TEXT,
                color_slot INTEGER CHECK (color_slot IS NULL OR (color_slot >= 0 AND color_slot <= 7)),
                is_pinned_tab INTEGER NOT NULL DEFAULT 0,
                pin_order INTEGER,
                updated_at_ms INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS device_directory_cache (
                device_id TEXT PRIMARY KEY,
                last_known_name TEXT NOT NULL,
                platform INTEGER NOT NULL,
                is_revoked INTEGER NOT NULL DEFAULT 0,
                revoked_at_ms INTEGER,
                last_seen_ms INTEGER
            );

            CREATE TABLE IF NOT EXISTS space_routing_rules (
                rule_id TEXT PRIMARY KEY,
                match_kind TEXT NOT NULL CHECK (match_kind IN ('app_id','domain','browser_profile','wifi_ssid','os_focus','schedule')),
                pattern TEXT NOT NULL,
                target_space INTEGER NOT NULL,
                priority INTEGER NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1
            );

            CREATE INDEX IF NOT EXISTS idx_space_routing_rules_priority
                ON space_routing_rules (enabled, priority ASC, rule_id ASC);
            "#,
        )?;

        crate::team_storage::init_team_schema(&conn)?;

        let storage = Self {
            conn: Mutex::new(conn),
            membership_revision: AtomicU64::new(0),
            media_capture_budget: AtomicU64::new(u64::MAX),
            clipboard_usage: Mutex::default(),
        };
        storage.migrate_deleted_at_ms()?;
        storage.migrate_otp_columns()?;
        storage.migrate_space_columns()?;
        storage.migrate_paste_copy_time()?;
        storage.migrate_component_sources()?;
        storage.migrate_legacy_blob_access()?;
        storage.migrate_team_staging()?;
        if version < SCHEMA_VERSION {
            let mut conn = storage.conn.lock().expect("db lock");
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if tx.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))? < SCHEMA_VERSION {
                tx.execute_batch(
                    "ALTER TABLE paste_items ADD COLUMN smart_lens TEXT;
                     UPDATE paste_items SET smart_lens = clipboard_lens(record_cbor) WHERE is_deleted = 0;
                     CREATE INDEX IF NOT EXISTS idx_paste_smart_lens ON paste_items (smart_lens, updated_phys_ms)
                         WHERE is_deleted = 0 AND local_only_deleted = 0;
                     CREATE INDEX IF NOT EXISTS idx_replica_circle_items ON replica_state (circle_id, item_id, scope);
                     CREATE INDEX IF NOT EXISTS idx_replica_ack_item ON replica_ack (item_id);
                     CREATE TABLE IF NOT EXISTS paste_fts_rows (
                         rowid INTEGER PRIMARY KEY,
                         item_id TEXT NOT NULL UNIQUE REFERENCES paste_items(id) ON DELETE CASCADE
                     );
                     INSERT OR IGNORE INTO paste_fts_rows(rowid, item_id)
                         SELECT MIN(f.rowid), f.item_id FROM paste_fts f
                         JOIN paste_items p ON p.id = f.item_id GROUP BY f.item_id;
                     DELETE FROM paste_fts WHERE rowid NOT IN (SELECT rowid FROM paste_fts_rows);
                     CREATE TRIGGER IF NOT EXISTS paste_fts_rows_delete AFTER DELETE ON paste_fts_rows
                         BEGIN DELETE FROM paste_fts WHERE rowid = OLD.rowid; END;
                     CREATE TABLE IF NOT EXISTS replica_eviction_revisions (
                         item_id TEXT PRIMARY KEY REFERENCES replica_evictions(item_id) ON DELETE CASCADE,
                         physical_ms INTEGER NOT NULL,
                         logical INTEGER NOT NULL,
                         node_id TEXT NOT NULL,
                         origin_device_id TEXT NOT NULL,
                         created_hlc BLOB NOT NULL
                     );
                     CREATE TABLE IF NOT EXISTS replica_decline (
                         peer_id TEXT NOT NULL, item_id TEXT NOT NULL, digest BLOB NOT NULL,
                         reason TEXT NOT NULL, retry_ms INTEGER NOT NULL,
                         PRIMARY KEY(peer_id, item_id)
                     );",
                )?;
                tx.execute(
                    "INSERT OR IGNORE INTO replica_eviction_revisions
                     SELECT item_id, ?1, 0, '', '', X'' FROM replica_evictions",
                    [now_unix_ms() as i64],
                )?;
                migrate_clipboard_expiry(&tx)?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            }
            tx.execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_paste_undo ON paste_items (id) WHERE is_deleted = 1;",
            )?;
            tx.commit()?;
        }
        storage.reconcile_legacy_search_rows()?;
        storage.backfill_device_directory_if_empty()?;
        storage.reconcile_tasks_on_startup()?;
        Ok(storage)
    }

    fn reconcile_legacy_search_rows(&self) -> Result<(), StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let lens_trigger_exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'paste_lens_invalidate')",
            [],
            |row| row.get(0),
        )?;
        tx.execute_batch(
            "DROP TRIGGER IF EXISTS paste_fts_rows_delete;
             DELETE FROM paste_fts_rows WHERE NOT EXISTS (
                 SELECT 1 FROM paste_fts f WHERE f.rowid = paste_fts_rows.rowid AND f.item_id = paste_fts_rows.item_id
             );
             INSERT OR IGNORE INTO paste_fts_rows(rowid, item_id)
                 SELECT MAX(f.rowid), f.item_id FROM paste_fts f
                 JOIN paste_items p ON p.id = f.item_id GROUP BY f.item_id;
             DELETE FROM paste_fts WHERE rowid NOT IN (SELECT rowid FROM paste_fts_rows);
             CREATE TRIGGER IF NOT EXISTS paste_fts_rows_delete_owned AFTER DELETE ON paste_fts_rows
                 BEGIN DELETE FROM paste_fts WHERE rowid = OLD.rowid AND item_id = OLD.item_id; END;
             CREATE TRIGGER IF NOT EXISTS paste_lens_invalidate AFTER UPDATE OF record_cbor ON paste_items
                 BEGIN UPDATE paste_items SET smart_lens = NULL WHERE id = NEW.id; END;",
        )?;
        tx.execute(
            "UPDATE paste_items SET smart_lens = clipboard_lens(record_cbor)
             WHERE is_deleted = 0 AND (smart_lens IS NULL OR NOT ?1)",
            [lens_trigger_exists],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Runs `f` with exclusive access to the underlying SQLCipher connection (used by `team_storage`).
    pub(crate) fn with_conn<F, T>(&self, f: F) -> Result<T, StorageError>
    where
        F: FnOnce(&mut Connection) -> Result<T, StorageError>,
    {
        let mut conn = self.conn.lock().expect("db lock");
        f(&mut conn)
    }

    /// Flushes and truncates the SQLite WAL file (safe to call on shutdown or before profile backup).
    pub fn checkpoint_wal(&self) -> Result<(), StorageError> {
        let conn = self.conn.lock().expect("db lock");
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        Ok(())
    }

    fn migrate_deleted_at_ms(&self) -> Result<(), StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let has_column: bool = {
            let mut stmt = conn.prepare("PRAGMA table_info(paste_items)")?;
            let names: Vec<String> = stmt
                .query_map([], |row| row.get::<_, String>(1))?
                .collect::<Result<_, _>>()?;
            names.iter().any(|n| n == "deleted_at_ms")
        };
        let tx = conn.transaction()?;
        if !has_column {
            tx.execute("ALTER TABLE paste_items ADD COLUMN deleted_at_ms INTEGER", [])?;
        }
        tx.execute(
            "UPDATE paste_items SET deleted_at_ms = updated_phys_ms
             WHERE (is_deleted = 1 OR local_only_deleted = 1) AND deleted_at_ms IS NULL",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn migrate_otp_columns(&self) -> Result<(), StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let names: Vec<String> = {
            let mut stmt = conn.prepare("PRAGMA table_info(paste_items)")?;
            let cols = stmt
                .query_map([], |row| row.get::<_, String>(1))?
                .collect::<Result<Vec<_>, _>>()?;
            cols
        };
        let has_is_otp = names.iter().any(|n| n == "is_otp");
        let has_otp_code = names.iter().any(|n| n == "otp_normalized_code");
        let tx = conn.transaction()?;
        if !has_is_otp {
            tx.execute(
                "ALTER TABLE paste_items ADD COLUMN is_otp INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        if !has_otp_code {
            tx.execute(
                "ALTER TABLE paste_items ADD COLUMN otp_normalized_code TEXT",
                [],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    fn migrate_space_columns(&self) -> Result<(), StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let names: Vec<String> = {
            let mut stmt = conn.prepare("PRAGMA table_info(paste_items)")?;
            let cols = stmt
                .query_map([], |row| row.get::<_, String>(1))?
                .collect::<Result<Vec<_>, _>>()?;
            cols
        };
        let has_space_id = names.iter().any(|n| n == "space_id");
        let has_is_bridged = names.iter().any(|n| n == "is_bridged");
        let tx = conn.transaction()?;
        if !has_space_id {
            tx.execute(
                "ALTER TABLE paste_items ADD COLUMN space_id INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        if !has_is_bridged {
            tx.execute(
                "ALTER TABLE paste_items ADD COLUMN is_bridged INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        let new_bridge_column = !names.iter().any(|n| n == "received_bridge");
        if new_bridge_column {
            tx.execute(
                "ALTER TABLE paste_items ADD COLUMN received_bridge INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        // Earlier builds already added the column but missed promoted bridges.
        if new_bridge_column || !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM kv_config WHERE key = 'promoted_bridge_backfill_v1')",
            [],
            |row| row.get::<_, bool>(0),
        )? {
            replication::backfill_received_bridges(&tx)?;
            tx.execute(
                "INSERT OR REPLACE INTO kv_config(key, value) VALUES ('promoted_bridge_backfill_v1', '1')",
                [],
            )?;
        }
        tx.execute_batch(
            r#"
            CREATE INDEX IF NOT EXISTS idx_paste_active_by_space_origin
                ON paste_items (is_deleted, local_only_deleted, space_id, origin_device_id, updated_phys_ms DESC, updated_logical DESC, id DESC, is_otp, expires_at_ms)
                WHERE is_deleted = 0 AND local_only_deleted = 0;

            CREATE INDEX IF NOT EXISTS idx_paste_active_by_origin
                ON paste_items (is_deleted, local_only_deleted, origin_device_id, updated_phys_ms DESC, updated_logical DESC, id DESC, is_otp, expires_at_ms)
                WHERE is_deleted = 0 AND local_only_deleted = 0;

            CREATE INDEX IF NOT EXISTS idx_paste_active_by_space
                ON paste_items (is_deleted, local_only_deleted, space_id, updated_phys_ms DESC, updated_logical DESC, id DESC)
                WHERE is_deleted = 0 AND local_only_deleted = 0;

            CREATE INDEX IF NOT EXISTS idx_paste_active_chrono
                ON paste_items (is_deleted, local_only_deleted, updated_phys_ms DESC, updated_logical DESC, id DESC)
                WHERE is_deleted = 0 AND local_only_deleted = 0;
            "#,
        )?;
        tx.commit()?;
        Ok(())
    }

    fn migrate_paste_copy_time(&self) -> Result<(), StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let done: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM kv_config WHERE key='paste_history_copy_time_v1')",
            [],
            |row| row.get(0),
        )?;
        if done {
            return Ok(());
        }
        // Generated columns keep rows from older writers sortable by capture time.
        // Indexing the columns also lets SQLite seek directly to a history cursor.
        tx.execute_batch(
            r#"
            ALTER TABLE paste_items ADD COLUMN copy_override_phys_ms INTEGER;
            ALTER TABLE paste_items ADD COLUMN copy_override_logical INTEGER;
            ALTER TABLE paste_items ADD COLUMN copied_phys_ms INTEGER GENERATED ALWAYS AS
                (COALESCE(copy_override_phys_ms, created_phys_ms)) VIRTUAL;
            ALTER TABLE paste_items ADD COLUMN copied_logical INTEGER GENERATED ALWAYS AS
                (COALESCE(copy_override_logical, created_logical)) VIRTUAL;

            -- Dedup looks up a particular code. The shelf and feed need the
            -- most recent codes across all values, in different sort orders.
            DROP INDEX IF EXISTS idx_paste_otp;
            CREATE INDEX idx_paste_otp
                ON paste_items (otp_normalized_code, copied_phys_ms DESC, copied_logical DESC)
                WHERE is_otp = 1;
            CREATE INDEX idx_paste_otp_chrono
                ON paste_items (copied_phys_ms DESC, copied_logical DESC, id DESC)
                WHERE is_otp = 1;
            CREATE INDEX idx_paste_otp_pinned
                ON paste_items (is_pinned DESC, copied_phys_ms DESC, copied_logical DESC, id DESC)
                WHERE is_otp = 1;

            DROP INDEX IF EXISTS idx_paste_updated;
            CREATE INDEX idx_paste_updated
                ON paste_items (is_deleted, local_only_deleted, is_pinned DESC, copied_phys_ms DESC, copied_logical DESC, id DESC);

            DROP INDEX IF EXISTS idx_paste_active_by_space_origin;
            CREATE INDEX idx_paste_active_by_space_origin
                ON paste_items (is_deleted, local_only_deleted, space_id, origin_device_id, copied_phys_ms DESC, copied_logical DESC, id DESC, is_otp, expires_at_ms)
                WHERE is_deleted = 0 AND local_only_deleted = 0;

            DROP INDEX IF EXISTS idx_paste_active_by_origin;
            CREATE INDEX idx_paste_active_by_origin
                ON paste_items (is_deleted, local_only_deleted, origin_device_id, copied_phys_ms DESC, copied_logical DESC, id DESC, is_otp, expires_at_ms)
                WHERE is_deleted = 0 AND local_only_deleted = 0;

            DROP INDEX IF EXISTS idx_paste_active_by_space;
            CREATE INDEX idx_paste_active_by_space
                ON paste_items (is_deleted, local_only_deleted, space_id, copied_phys_ms DESC, copied_logical DESC, id DESC)
                WHERE is_deleted = 0 AND local_only_deleted = 0;

            DROP INDEX IF EXISTS idx_paste_active_chrono;
            CREATE INDEX idx_paste_active_chrono
                ON paste_items (is_deleted, local_only_deleted, copied_phys_ms DESC, copied_logical DESC, id DESC)
                WHERE is_deleted = 0 AND local_only_deleted = 0;

            INSERT OR REPLACE INTO kv_config (key, value)
                VALUES ('paste_history_copy_time_v1', '1'), ('paste_indexes_id_tiebreak_v1', '1');
            "#,
        )?;
        tx.commit()?;
        Ok(())
    }

    fn backfill_device_directory_if_empty(&self) -> Result<(), StorageError> {
        let count: i64 = self.conn.lock().expect("db lock").query_row(
            "SELECT COUNT(*) FROM device_directory_cache",
            [],
            |r| r.get(0),
        )?;
        if count == 0 {
            if let Ok(Some(snap)) = self.load_circle_snapshot() {
                let _ = self.backfill_device_directory_from_snapshot(&snap);
            }
        }
        Ok(())
    }

    fn migrate_team_staging(&self) -> Result<(), StorageError> {
        if self.read_config("team_staged_clips_v1")?.is_some() {
            return Ok(());
        }
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Older Team file staging recorded stored bytes but never created a personal
        // replica. Regular captures (including private ones) always created a replica.
        tx.execute(
            "INSERT OR IGNORE INTO team_staged_clips (item_id)
             SELECT m.item_id FROM clipboard_media_size m
             JOIN paste_items p ON p.id = m.item_id
             WHERE p.primary_type = ?1
               AND NOT EXISTS (SELECT 1 FROM replica_state s WHERE s.item_id = m.item_id)
               AND NOT EXISTS (SELECT 1 FROM backup_restore_sources b WHERE b.restored_id = m.item_id)",
            [PasteType::File.as_u8()],
        )?;
        tx.execute("INSERT OR IGNORE INTO kv_config (key, value) VALUES ('team_staged_clips_v1', '1')", [])?;
        tx.commit()?;
        Ok(())
    }

    fn migrate_component_sources(&self) -> Result<(), StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction()?;
        let done: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM kv_config WHERE key='component_sources_v1')",
            [],
            |row| row.get(0),
        )?;
        if done {
            return Ok(());
        }
        {
            let mut stmt = tx.prepare("SELECT p.record_cbor, r.rep_index, r.local_ref_path
                FROM paste_representations r JOIN paste_items p ON p.id=r.item_id WHERE r.rep_type=3")?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, u32>(1)? as usize,
                    row.get::<_, Option<String>>(2)?,
                ))
            })?;
            for row in rows {
                let (bytes, index, path) = row?;
                let Ok(record) = ciborium::from_reader::<PasteRecord, _>(bytes.as_slice()) else {
                    tracing::warn!("could not migrate one clipboard file record");
                    continue;
                };
                let Some(blob) = record
                    .representations
                    .get(index)
                    .and_then(|r| r.blob_ref.as_ref())
                else {
                    continue;
                };
                index_manifest(&tx, &record.id.to_string(), blob)?;
                let Some(path) = path else {
                    continue;
                };
                // v0.2.0 retained one path per representation. A matching relative
                // suffix anchors the original directory tree. Candidates are size
                // checked here and content verified when opened by the blob store.
                if blob.file_manifest.len() <= 1 {
                    continue;
                }
                let anchor = Path::new(&path);
                if let Some(entry) = blob
                    .file_manifest
                    .iter()
                    .find(|entry| !entry.is_dir && anchor.ends_with(&entry.relative_path))
                {
                    let suffix = Path::new(&entry.relative_path);
                    let Some(base) = anchor.ancestors().nth(suffix.components().count()) else {
                        continue;
                    };
                    for candidate in &blob.file_manifest {
                        if candidate.is_dir
                            || unisync_protocol::validate_relative_path(&candidate.relative_path)
                                .is_err()
                        {
                            continue;
                        }
                        let path = base.join(&candidate.relative_path);
                        if path
                            .metadata()
                            .is_ok_and(|m| m.is_file() && m.len() == candidate.size_bytes)
                        {
                            tx.execute(
                                "INSERT OR IGNORE INTO component_sources VALUES (?1, ?2, ?3)",
                                params![
                                    record.id.to_string(),
                                    candidate.blake3.as_slice(),
                                    path.to_string_lossy()
                                ],
                            )?;
                        }
                    }
                } else if let Ok((hash, size)) =
                    crate::blob_store::BlobStore::hash_local_file(anchor)
                {
                    if blob
                        .file_manifest
                        .iter()
                        .any(|e| !e.is_dir && e.blake3 == hash && e.size_bytes == size)
                    {
                        tx.execute(
                            "INSERT OR IGNORE INTO component_sources VALUES (?1, ?2, ?3)",
                            params![record.id.to_string(), hash.as_slice(), path],
                        )?;
                    }
                }
            }
        }
        tx.execute(
            "INSERT INTO kv_config VALUES ('component_sources_v1', '1')",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Resets any `IN_PROGRESS` tasks interrupted by a previous crash back to `PENDING`
    /// so deferred deletes and pending sync pushes are NEVER orphaned.
    pub fn reconcile_tasks_on_startup(&self) -> Result<usize, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let now = now_unix_ms() as i64;
        let count = conn.execute(
            "UPDATE durable_tasks SET status = 'PENDING', next_run_at_ms = ?1, updated_at_ms = ?1 WHERE status = 'IN_PROGRESS'",
            params![now],
        )?;
        Ok(count)
    }

    /// Persists the verified Signed Device Circle snapshot atomically and backfills
    /// `device_directory_cache` from its `epoch_chain` so revoked device names are preserved.
    pub fn save_circle_snapshot(&self, snapshot: &CircleSnapshot) -> Result<(), StorageError> {
        self.save_circle_and_config(snapshot, &[])
    }

    pub(crate) fn membership_revision(&self) -> u64 {
        self.membership_revision.load(AtomicOrdering::Acquire)
    }

    pub(crate) fn save_circle_and_config(
        &self,
        snapshot: &CircleSnapshot,
        config: &[(&str, &str)],
    ) -> Result<(), StorageError> {
        let mut bytes = Vec::new();
        ciborium::into_writer(snapshot, &mut bytes)
            .map_err(|e| StorageError::Cbor(e.to_string()))?;
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction()?;
        let circle_id = snapshot.latest_epoch.body.circle_id.to_hex();
        // A new admission with the same key must negotiate capabilities again.
        // Keep the last known routes, but discard observations from prior membership.
        // A winning fork can replace earlier admissions even at a lower height.
        // Only the identical signed prefix is safe to skip. A missing or damaged
        // previous snapshot forces a full scan, including the local admission.
        let previous: Option<Vec<u8>> = tx.query_row(
            "SELECT snapshot_cbor FROM circle_state WHERE id = 1 AND circle_id = ?1",
            [&circle_id],
            |row| row.get(0),
        ).optional()?;
        let common = previous.as_deref()
            .and_then(|raw| ciborium::from_reader::<CircleSnapshot, _>(raw).ok())
            .map_or(0, |old| old.epoch_chain.iter().zip(&snapshot.epoch_chain)
                .take_while(|(before, after)| before == after).count());
        remote_control::prune_peers(&tx, snapshot, &circle_id)?;
        for epoch in &snapshot.epoch_chain[common..] {
            let id = match &epoch.body.action {
                CircleAction::RevokeMember { revoked_device_id, .. } => *revoked_device_id,
                CircleAction::AddMember { member } => member.device_id,
                _ => continue,
            };
            let key = format!("contact/{}/{id}", snapshot.latest_epoch.body.circle_id);
            // A missed revoke + re-admission in the same chain must not resurrect consent.
            tx.execute("DELETE FROM remote_peers WHERE peer_id = ?1 OR local_id = ?1", [id.to_hex()])?;
            tx.execute(
                "UPDATE kv_config SET value = json_remove(value, '$.supports_spaces')
                 WHERE key = ?1 AND json_valid(value)",
                [key],
            )?;
        }
        tx.execute(
            "INSERT INTO circle_state (id, circle_id, epoch, snapshot_cbor)
             VALUES (1, ?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET circle_id = excluded.circle_id, epoch = excluded.epoch, snapshot_cbor = excluded.snapshot_cbor",
            params![
                &circle_id,
                snapshot.latest_epoch.body.epoch as i64,
                bytes
            ],
        )?;
        // MCP can explicitly queue a share before the native engine creates its first circle.
        tx.execute(
            "UPDATE replica_state SET circle_id = ?1 WHERE circle_id = '' AND scope > 0",
            [&circle_id],
        )?;
        backfill_device_directory_tx(&tx, snapshot)?;
        for &(key, value) in config {
            tx.execute(
                "INSERT OR REPLACE INTO kv_config (key,value) VALUES (?1,?2)",
                params![key, value],
            )?;
        }
        tx.commit()?;
        self.membership_revision.fetch_add(1, AtomicOrdering::Release);
        Ok(())
    }

    pub fn load_circle_snapshot(&self) -> Result<Option<CircleSnapshot>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let raw: Option<Vec<u8>> = conn
            .query_row(
                "SELECT snapshot_cbor FROM circle_state WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        match raw {
            Some(bytes) => {
                let snap = ciborium::from_reader(bytes.as_slice())
                    .map_err(|e| StorageError::Cbor(e.to_string()))?;
                Ok(Some(snap))
            }
            None => Ok(None),
        }
    }

    // ── Device Tab Prefs, Device Directory Cache & Space Routing Rules ─────────────────────────

    /// Reads local Quick Shelf device tab customization for `device_id`.
    pub fn get_device_tab_pref(
        &self,
        device_id: DeviceId,
    ) -> Result<Option<DeviceTabPref>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        type DeviceTabPrefRow = (String, Option<String>, Option<i64>, bool, Option<i64>, i64);
        let row: Option<DeviceTabPrefRow> = conn
            .query_row(
                "SELECT device_id, local_alias, color_slot, is_pinned_tab != 0, pin_order, updated_at_ms
                 FROM device_tab_prefs WHERE device_id = ?1",
                params![device_id.to_hex()],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()?;
        match row {
            Some((did_s, local_alias, color_slot, is_pinned_tab, pin_order, updated_at_ms)) => {
                let parsed_id = DeviceId::from_hex(&did_s)
                    .map_err(|e| StorageError::Corrupt(e.to_string()))?;
                Ok(Some(DeviceTabPref {
                    device_id: parsed_id,
                    local_alias,
                    color_slot: color_slot.map(|v| v as u8),
                    is_pinned_tab,
                    pin_order: pin_order.map(|v| v as u8),
                    updated_at_ms: updated_at_ms as u64,
                }))
            }
            None => Ok(None),
        }
    }

    /// Upserts local Quick Shelf tab preferences for a device, enforcing `color_slot <= 7`,
    /// clean alias validation (`<= 64B`, no control chars), and consistent `pin_order`.
    pub fn set_device_tab_pref(&self, pref: &DeviceTabPref) -> Result<(), StorageError> {
        if let Some(slot) = pref.color_slot {
            if slot > 7 {
                return Err(StorageError::Corrupt(format!(
                    "device_tab_prefs.color_slot must be 0..=7, got {slot}"
                )));
            }
        }
        let normalized_alias: Option<String> = match pref.local_alias.as_deref() {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else if trimmed.len() > 64 || trimmed.chars().any(char::is_control) {
                    return Err(StorageError::Corrupt(
                        "device_tab_prefs.local_alias must be <= 64 UTF-8 bytes without control characters"
                            .into(),
                    ));
                } else {
                    Some(trimmed.to_string())
                }
            }
            None => None,
        };

        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction()?;
        let effective_pin_order: Option<i64> = if !pref.is_pinned_tab {
            None
        } else if let Some(order) = pref.pin_order {
            Some(order as i64)
        } else {
            let next_order: i64 = tx.query_row(
                "SELECT COALESCE(MAX(pin_order) + 1, 0) FROM device_tab_prefs
                 WHERE is_pinned_tab = 1 AND device_id != ?1",
                params![pref.device_id.to_hex()],
                |r| r.get(0),
            )?;
            Some(next_order)
        };

        tx.execute(
            "INSERT INTO device_tab_prefs (device_id, local_alias, color_slot, is_pinned_tab, pin_order, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(device_id) DO UPDATE SET
                local_alias = excluded.local_alias,
                color_slot = excluded.color_slot,
                is_pinned_tab = excluded.is_pinned_tab,
                pin_order = excluded.pin_order,
                updated_at_ms = excluded.updated_at_ms",
            params![
                pref.device_id.to_hex(),
                normalized_alias.as_deref(),
                pref.color_slot.map(|v| v as i64),
                pref.is_pinned_tab as i64,
                effective_pin_order,
                pref.updated_at_ms as i64,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn delete_device_tab_pref(&self, device_id: DeviceId) -> Result<bool, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let changed = conn.execute(
            "DELETE FROM device_tab_prefs WHERE device_id = ?1",
            params![device_id.to_hex()],
        )?;
        Ok(changed > 0)
    }

    /// Lists all local device tab preferences ordered by pinned tabs (`pin_order ASC`) first.
    pub fn list_device_tab_prefs(&self) -> Result<Vec<DeviceTabPref>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn.prepare(
            "SELECT device_id, local_alias, color_slot, is_pinned_tab != 0, pin_order, updated_at_ms
             FROM device_tab_prefs
             ORDER BY is_pinned_tab DESC, COALESCE(pin_order, 255) ASC, device_id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, bool>(3)?,
                r.get::<_, Option<i64>>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (did_s, local_alias, color_slot, is_pinned_tab, pin_order, updated_at_ms) = row?;
            let device_id =
                DeviceId::from_hex(&did_s).map_err(|e| StorageError::Corrupt(e.to_string()))?;
            out.push(DeviceTabPref {
                device_id,
                local_alias,
                color_slot: color_slot.map(|v| v as u8),
                is_pinned_tab,
                pin_order: pin_order.map(|v| v as u8),
                updated_at_ms: updated_at_ms as u64,
            });
        }
        Ok(out)
    }

    /// Walks `snapshot.epoch_chain` (`Create` / `AddMember` / `UpdateProfile` / `RevokeMember`)
    /// to populate/update `device_directory_cache`, preserving human names for revoked devices.
    pub fn backfill_device_directory_from_snapshot(
        &self,
        snapshot: &CircleSnapshot,
    ) -> Result<usize, StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction()?;
        let count = backfill_device_directory_tx(&tx, snapshot)?;
        tx.commit()?;
        Ok(count)
    }

    pub fn list_device_directory(&self) -> Result<Vec<DeviceDirectoryEntry>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn.prepare(
            "SELECT device_id, last_known_name, platform, is_revoked != 0, revoked_at_ms, last_seen_ms
             FROM device_directory_cache
             ORDER BY is_revoked ASC, COALESCE(last_seen_ms, 0) DESC, device_id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, bool>(3)?,
                r.get::<_, Option<i64>>(4)?,
                r.get::<_, Option<i64>>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (did_s, last_known_name, platform_i, is_revoked, revoked_at_ms, last_seen_ms) =
                row?;
            let device_id =
                DeviceId::from_hex(&did_s).map_err(|e| StorageError::Corrupt(e.to_string()))?;
            let platform = platform_from_u8(platform_i as u8).ok_or_else(|| {
                StorageError::Corrupt(format!("invalid PlatformKind: {platform_i}"))
            })?;
            out.push(DeviceDirectoryEntry {
                device_id,
                last_known_name,
                platform,
                is_revoked,
                revoked_at_ms: revoked_at_ms.map(|v| v as u64),
                last_seen_ms: last_seen_ms.map(|v| v as u64),
            });
        }
        Ok(out)
    }

    pub fn get_device_directory_entry(
        &self,
        device_id: DeviceId,
    ) -> Result<Option<DeviceDirectoryEntry>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        type DeviceDirectoryRow = (String, String, i64, bool, Option<i64>, Option<i64>);
        let row: Option<DeviceDirectoryRow> = conn
            .query_row(
                "SELECT device_id, last_known_name, platform, is_revoked != 0, revoked_at_ms, last_seen_ms
                 FROM device_directory_cache WHERE device_id = ?1",
                params![device_id.to_hex()],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()?;
        match row {
            Some((did_s, last_known_name, platform_i, is_revoked, revoked_at_ms, last_seen_ms)) => {
                let device_id = DeviceId::from_hex(&did_s)
                    .map_err(|e| StorageError::Corrupt(e.to_string()))?;
                let platform = platform_from_u8(platform_i as u8).ok_or_else(|| {
                    StorageError::Corrupt(format!("invalid PlatformKind: {platform_i}"))
                })?;
                Ok(Some(DeviceDirectoryEntry {
                    device_id,
                    last_known_name,
                    platform,
                    is_revoked,
                    revoked_at_ms: revoked_at_ms.map(|v| v as u64),
                    last_seen_ms: last_seen_ms.map(|v| v as u64),
                }))
            }
            None => Ok(None),
        }
    }

    /// Resolves a human-friendly device name obeying `swarm-01` §2.5 priority:
    /// 1. `device_tab_prefs.local_alias`
    /// 2. Live `DeviceProfile.device_name` from `live_members`
    /// 3. Historical `device_directory_cache.last_known_name` (eliminates raw hex fallback for revoked peers!)
    /// 4. Final fallback: `Unknown Device · <4-hex>`
    pub fn resolve_device_name(
        &self,
        device_id: DeviceId,
        live_members: &[DeviceProfile],
    ) -> String {
        if let Ok(Some(pref)) = self.get_device_tab_pref(device_id) {
            if let Some(alias) = pref.local_alias {
                let trimmed = alias.trim();
                if !trimmed.is_empty() {
                    return trimmed.to_string();
                }
            }
        }
        if let Some(member) = live_members.iter().find(|m| m.device_id == device_id) {
            let trimmed = member.device_name.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        if let Ok(Some(entry)) = self.get_device_directory_entry(device_id) {
            let trimmed = entry.last_known_name.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        let hex_id = device_id.to_hex();
        format!("Unknown Device · {}", &hex_id[..4.min(hex_id.len())])
    }

    /// Upserts a local Space auto-routing rule (`space_routing_rules`).
    pub fn upsert_space_routing_rule(
        &self,
        rule: &SpaceRoutingRuleRow,
    ) -> Result<(), StorageError> {
        if rule.rule_id.trim().is_empty() {
            return Err(StorageError::Corrupt(
                "space_routing_rules.rule_id must not be empty".into(),
            ));
        }
        if rule.pattern.trim().is_empty() {
            return Err(StorageError::Corrupt(
                "space_routing_rules.pattern must not be empty".into(),
            ));
        }
        let conn = self.conn.lock().expect("db lock");
        conn.execute(
            "INSERT INTO space_routing_rules (rule_id, match_kind, pattern, target_space, priority, enabled)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(rule_id) DO UPDATE SET
                match_kind = excluded.match_kind,
                pattern = excluded.pattern,
                target_space = excluded.target_space,
                priority = excluded.priority,
                enabled = excluded.enabled",
            params![
                &rule.rule_id,
                rule.match_kind.as_str(),
                &rule.pattern,
                rule.target_space.as_u8() as i64,
                rule.priority as i64,
                rule.enabled as i64,
            ],
        )?;
        Ok(())
    }

    pub fn delete_space_routing_rule(&self, rule_id: &str) -> Result<bool, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let changed = conn.execute(
            "DELETE FROM space_routing_rules WHERE rule_id = ?1",
            params![rule_id],
        )?;
        Ok(changed > 0)
    }

    /// Lists persisted Space auto-routing rules ordered by `priority ASC, rule_id ASC`.
    pub fn list_space_routing_rules(&self) -> Result<Vec<SpaceRoutingRuleRow>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn.prepare(
            "SELECT rule_id, match_kind, pattern, target_space, priority, enabled != 0
             FROM space_routing_rules
             ORDER BY priority ASC, rule_id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, bool>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (rule_id, kind_s, pattern, space_i, priority, enabled) = row?;
            let match_kind = crate::spaces::SpaceRuleMatchKind::from_str_loose(&kind_s)
                .ok_or_else(|| {
                    StorageError::Corrupt(format!("invalid space_routing_rules.match_kind: {kind_s}"))
                })?;
            let target_space = SpaceId::from_u8(space_i as u8).ok_or_else(|| {
                StorageError::Corrupt(format!("invalid space_routing_rules.target_space: {space_i}"))
            })?;
            out.push(SpaceRoutingRuleRow {
                rule_id,
                match_kind,
                pattern,
                target_space,
                priority: priority as i32,
                enabled,
            });
        }
        Ok(out)
    }

    /// Inserts or promotes a clipboard item into a specific UniSync Space (`Personal` or `Work`),
    /// recording `is_bridged` and optional `local_blob_refs` manifest hashes atomically.
    pub fn insert_paste_in_space(
        &self,
        rec: &PasteRecord,
        space_id: SpaceId,
        is_bridged: bool,
        local_blob_refs: &[[u8; 32]],
        is_local_capture: bool,
    ) -> Result<InsertOutcome, StorageError> {
        let extra = PasteSideIndex {
            manifest_hashes: local_blob_refs,
            component_sources: &[],
            stored_media_bytes: None,
            ..Default::default()
        };
        self.insert_paste_inner(
            rec,
            &[],
            &extra,
            is_local_capture,
            SharingScope::Local,
            &[],
            None,
            crate::otp::DEFAULT_OTP_DEDUP_WINDOW_SECS,
            Some((space_id, is_bridged)),
        )
    }

    /// Reassigns an existing clipboard item's Space and bridge flag.
    pub fn set_item_space(
        &self,
        item_id: Uuid,
        space_id: SpaceId,
        is_bridged: bool,
    ) -> Result<bool, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let changed = conn.execute(
            "UPDATE paste_items SET space_id = ?2, is_bridged = MAX(received_bridge, ?3) WHERE id = ?1",
            params![item_id.to_string(), space_id.as_u8() as i64, is_bridged as i64],
        )?;
        Ok(changed > 0)
    }

    // Keep outbound grant markers separate from received, non-forwardable copies.
    pub(crate) fn restore_bridge_flags(&self, active: &[Uuid]) -> Result<(), StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction()?;
        tx.execute("UPDATE paste_items SET is_bridged = received_bridge WHERE is_bridged != received_bridge", [])?;
        for id in active {
            tx.execute(
                "UPDATE paste_items SET is_bridged = 1 WHERE id = ?1",
                [id.to_string()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn outbound_space(&self, item: Uuid) -> Result<Option<SpaceId>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let space: Option<u8> = conn
            .query_row(
                "SELECT space_id FROM paste_items WHERE id = ?1 AND received_bridge = 0",
                [item.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(space.and_then(SpaceId::from_u8))
    }

    /// Reads `(space_id, is_bridged)` for a single clipboard item.
    pub fn get_item_space(
        &self,
        item_id: Uuid,
    ) -> Result<Option<(SpaceId, bool)>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let row: Option<(i64, bool)> = conn
            .query_row(
                "SELECT space_id, is_bridged != 0 FROM paste_items WHERE id = ?1",
                params![item_id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(row.map(|(s, bridged)| (SpaceId::from_u8(s as u8).unwrap_or_default(), bridged)))
    }

    pub(crate) fn local_schedule_time(&self, unix_ms: u64) -> Result<Option<(u8, u16)>, StorageError> {
        self.schedule_time(unix_ms, "localtime")
    }

    fn schedule_time(&self, unix_ms: u64, modifier: &str) -> Result<Option<(u8, u16)>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        Ok(conn.query_row(
            "SELECT (CAST(strftime('%w', ?1, 'unixepoch', ?2) AS INTEGER) + 6) % 7,
                    CAST(strftime('%H', ?1, 'unixepoch', ?2) AS INTEGER) * 60 +
                    CAST(strftime('%M', ?1, 'unixepoch', ?2) AS INTEGER)",
            params![i64::try_from(unix_ms / 1_000).unwrap_or(i64::MAX), modifier],
            |row| Ok(row.get::<_, Option<u8>>(0)?.zip(row.get::<_, Option<u16>>(1)?)),
        )?)
    }

    /// Batch-loads `(space_id, is_bridged)` for many clipboard items without CBOR deserialization.
    pub fn get_items_spaces(
        &self,
        item_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, (SpaceId, bool)>, StorageError> {
        self.read_item_spaces(item_ids, false)
    }

    /// Read the immutable origin separately from the outgoing grant cache.
    pub(crate) fn get_item_space_origins(
        &self,
        item_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, (SpaceId, bool)>, StorageError> {
        self.read_item_spaces(item_ids, true)
    }

    fn read_item_spaces(
        &self,
        item_ids: &[Uuid],
        origins: bool,
    ) -> Result<HashMap<Uuid, (SpaceId, bool)>, StorageError> {
        let flag = if origins { "received_bridge" } else { "is_bridged" };
        if item_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let conn = self.conn.lock().expect("db lock");
        let mut out = HashMap::with_capacity(item_ids.len());
        for chunk in item_ids.chunks(500) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "SELECT id, space_id, {flag} != 0 FROM paste_items WHERE id IN ({placeholders})"
            );
            let id_strings: Vec<String> = chunk.iter().map(Uuid::to_string).collect();
            let params_refs: Vec<&dyn rusqlite::ToSql> = id_strings
                .iter()
                .map(|s| s as &dyn rusqlite::ToSql)
                .collect();
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params_refs.as_slice(), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            })?;
            for row in rows {
                let (id_s, space_i, bridged) = row?;
                if let Ok(uuid) = Uuid::parse_str(&id_s) {
                    let space = SpaceId::from_u8(space_i as u8).unwrap_or_default();
                    out.insert(uuid, (space, bridged));
                }
            }
        }
        Ok(out)
    }

    /// Inserts or promotes a clipboard item with:
    /// - strict path validation
    /// - 24-hour non-file hash deduplication (promotes timestamp, keeps tags/pins)
    /// - ±5-second local image duplicate suppression
    /// - causal HLC reconciliation for incoming remote items
    /// - FTS5 search index update (CJK-tokenized)
    pub fn insert_or_merge_paste(
        &self,
        record: &PasteRecord,
        local_ref_paths: &[(usize, PathBuf)],
        is_local_capture: bool,
    ) -> Result<InsertOutcome, StorageError> {
        self.insert_scoped_paste(record, local_ref_paths, is_local_capture, SharingScope::Local)
    }

    pub fn insert_scoped_paste(
        &self,
        record: &PasteRecord,
        local_ref_paths: &[(usize, PathBuf)],
        is_local_capture: bool,
        scope: SharingScope,
    ) -> Result<InsertOutcome, StorageError> {
        self.insert_paste_with_offers(record, local_ref_paths, is_local_capture, scope, &[], None)
    }

    pub(crate) fn insert_paste_with_offers(
        &self,
        record: &PasteRecord,
        local_ref_paths: &[(usize, PathBuf)],
        is_local_capture: bool,
        scope: SharingScope,
        live_peers: &[DeviceId],
        browser_relay_key: Option<&str>,
    ) -> Result<InsertOutcome, StorageError> {
        self.insert_paste_with_offers_and_index(
            record,
            local_ref_paths,
            &PasteSideIndex::default(),
            is_local_capture,
            scope,
            live_peers,
            browser_relay_key,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn insert_paste_with_offers_and_index(
        &self,
        record: &PasteRecord,
        local_ref_paths: &[(usize, PathBuf)],
        extra: &PasteSideIndex<'_>,
        is_local_capture: bool,
        scope: SharingScope,
        live_peers: &[DeviceId],
        browser_relay_key: Option<&str>,
    ) -> Result<InsertOutcome, StorageError> {
        self.insert_paste_with_offers_and_otp_window(
            record,
            local_ref_paths,
            extra,
            is_local_capture,
            scope,
            live_peers,
            browser_relay_key,
            crate::otp::DEFAULT_OTP_DEDUP_WINDOW_SECS,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn insert_paste_with_offers_and_otp_window(
        &self,
        record: &PasteRecord,
        local_ref_paths: &[(usize, PathBuf)],
        extra: &PasteSideIndex<'_>,
        is_local_capture: bool,
        scope: SharingScope,
        live_peers: &[DeviceId],
        browser_relay_key: Option<&str>,
        otp_dedup_window_secs: u64,
    ) -> Result<InsertOutcome, StorageError> {
        self.insert_paste_inner(
            record,
            local_ref_paths,
            extra,
            is_local_capture,
            scope,
            live_peers,
            browser_relay_key,
            otp_dedup_window_secs,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn insert_paste_inner(
        &self,
        record: &PasteRecord,
        local_ref_paths: &[(usize, PathBuf)],
        extra: &PasteSideIndex<'_>,
        is_local_capture: bool,
        scope: SharingScope,
        live_peers: &[DeviceId],
        browser_relay_key: Option<&str>,
        otp_dedup_window_secs: u64,
        space_override: Option<(SpaceId, bool)>,
    ) -> Result<InsertOutcome, StorageError> {
        let target_space_i = space_override
            .map(|(s, _)| s.as_u8() as i64)
            .unwrap_or(SpaceId::Personal.as_u8() as i64);
        let protected_record;
        let record = if record.expires_at_ms.is_some()
            && crate::otp::clipboard_otp_has_other_content(record)
        {
            protected_record = {
                let mut record = record.clone();
                crate::otp::protect_clipboard_otp(&mut record);
                record
            };
            &protected_record
        } else {
            record
        };
        record
            .validate_file_paths()
            .map_err(StorageError::UnsafePath)?;
        if record.copied_hlc.as_deref().is_some_and(|&copied| {
            copied < record.created_hlc || copied > record.updated_hlc || copied.physical_ms > i64::MAX as u64
        }) {
            return Err(StorageError::Replication("invalid clipboard copy time".into()));
        }

        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction()?;

        // 1. If exact UUID already exists (e.g., catch-up replay), keep whichever has higher updated_hlc
        let existing_by_id: Option<Vec<u8>> = tx
            .query_row(
                "SELECT record_cbor FROM paste_items WHERE id = ?1",
                params![record.id.to_string()],
                |r| r.get(0),
            )
            .optional()?;

        if let Some(existing_raw) = existing_by_id {
            let mut existing: PasteRecord = ciborium::from_reader(existing_raw.as_slice())
                .map_err(|e| StorageError::Cbor(e.to_string()))?;
            if replica_state(&tx, record.id)?.is_some()
                || record.origin_device_id != existing.origin_device_id
                || record.created_hlc != existing.created_hlc
            {
                return Ok(InsertOutcome::IgnoredOlderThanExisting);
            }
            if !replication::base_wins(record, &existing)? {
                // A legacy history packet may carry copy evidence that a later
                // edit dropped. Leave local files, pending mutations and tags intact.
                let Some(copied) = record.copied_hlc.as_deref().copied().filter(|time| {
                    *time > existing.last_copied_hlc() && !existing.is_deleted
                }) else {
                    return Ok(InsertOutcome::IgnoredOlderThanExisting);
                };
                existing.copied_hlc = Some(Box::new(copied));
                let mut bytes = Vec::new();
                ciborium::into_writer(&existing, &mut bytes)
                    .map_err(|e| StorageError::Cbor(e.to_string()))?;
                tx.execute(
                    "UPDATE paste_items SET record_cbor = ?2, copy_override_phys_ms = ?3,
                        copy_override_logical = ?4 WHERE id = ?1",
                    params![record.id.to_string(), bytes, copied.physical_ms as i64, copied.logical],
                )?;
                tx.commit()?;
                return Ok(InsertOutcome::PromotedExisting(existing));
            }
            let mut record = replication::apply_pending(&tx, record.clone())?;
            record.copied_hlc = record.copied_hlc.max(existing.copied_hlc);
            write_paste_row_with_space(&tx, &record, local_ref_paths, space_override)?;
            write_side_index(&tx, record.id, extra)?;
            update_cursor(&tx, record.origin_device_id, record.updated_hlc)?;
            tx.commit()?;
            return Ok(InsertOutcome::PromotedExisting(record.clone()));
        }

        // 1b. Cross-source OTP deduplication: if an active, unexpired, non-deleted OTP with the
        //     same `normalized_code` exists within `otp_dedup_window_secs`, enrich that existing
        //     record's metadata (`service_name`, `domain_hint`, `sender_label`, `confidence`,
        //     `expires_at_ms`) instead of creating a duplicate!
        if !record.is_deleted && otp_dedup_window_secs > 0 && record.expires_at_ms.is_some() {
            if let Some(ref incoming_otp) = record.otp_info {
                let ref_now_ms = record.updated_hlc.physical_ms;
                let window_ms = otp_dedup_window_secs.saturating_mul(1_000);
                let cutoff_ms = ref_now_ms.saturating_sub(window_ms) as i64;
                let existing_otp_raw: Option<Vec<u8>> = tx
                    .query_row(
                        "SELECT record_cbor FROM paste_items
                         WHERE is_otp = 1 AND otp_normalized_code = ?1
                           AND is_deleted = 0 AND local_only_deleted = 0
                           AND space_id = ?4
                           AND id NOT IN (SELECT item_id FROM team_staged_clips)
                           AND COALESCE((SELECT scope FROM replica_state WHERE item_id = paste_items.id), 0) = ?5
                           AND expires_at_ms > ?2
                           AND copied_phys_ms >= ?3
                         ORDER BY copied_phys_ms DESC, copied_logical DESC
                         LIMIT 1",
                        params![
                            &incoming_otp.normalized_code,
                            ref_now_ms as i64,
                            cutoff_ms,
                            target_space_i,
                            replication::scope_value(scope),
                        ],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(raw) = existing_otp_raw {
                    let mut existing: PasteRecord = ciborium::from_reader(raw.as_slice())
                        .map_err(|e| StorageError::Cbor(e.to_string()))?;
                    let next_hlc = if record.updated_hlc > existing.updated_hlc {
                        record.updated_hlc
                    } else if let Some(next_log) = existing.updated_hlc.logical.checked_add(1) {
                        HlcTimestamp::new(
                            existing.updated_hlc.physical_ms,
                            next_log,
                            record.updated_hlc.node_id,
                        )
                    } else {
                        HlcTimestamp::new(
                            existing.updated_hlc.physical_ms.saturating_add(1),
                            0,
                            record.updated_hlc.node_id,
                        )
                    };
                    if let Some(ref mut cur_otp) = existing.otp_info {
                        let prefer_incoming = incoming_otp.confidence > cur_otp.confidence;
                        if (cur_otp.service_name.is_none() || prefer_incoming)
                            && incoming_otp.service_name.is_some()
                        {
                            cur_otp.service_name = incoming_otp.service_name.clone();
                        }
                        if (cur_otp.domain_hint.is_none() || prefer_incoming)
                            && incoming_otp.domain_hint.is_some()
                        {
                            cur_otp.domain_hint = incoming_otp.domain_hint.clone();
                        }
                        if (cur_otp.sender_label.is_none() || prefer_incoming)
                            && incoming_otp.sender_label.is_some()
                        {
                            cur_otp.sender_label = incoming_otp.sender_label.clone();
                        }
                        if prefer_incoming {
                            cur_otp.confidence = incoming_otp.confidence;
                            cur_otp.code = incoming_otp.code.clone();
                        }
                    }
                    existing.expires_at_ms = match (existing.expires_at_ms, record.expires_at_ms) {
                        (Some(a), Some(b)) => Some(a.max(b)),
                        _ => None,
                    };
                    if existing.source_app_name.is_none() && record.source_app_name.is_some() {
                        existing.source_app_name = record.source_app_name.clone();
                    }
                    existing.updated_hlc = next_hlc;
                    existing.copied_hlc = Some(Box::new(next_hlc));

                    if let Some(mut state) = replica_state(&tx, existing.id)? {
                        state.base.otp_info = existing.otp_info.clone();
                        state.base.expires_at_ms = existing.expires_at_ms;
                        state.base.source_app_name = existing.source_app_name.clone();
                        state.base.updated_hlc = existing.updated_hlc;
                        state.base.copied_hlc = existing.copied_hlc.clone();
                        replication::save_state(&tx, &state)?;
                        if is_local_capture && scope != SharingScope::Local {
                            replication::replace_live_offers(
                                &tx,
                                existing.id,
                                record.id,
                                live_peers,
                                browser_relay_key,
                            )?;
                        }
                    }
                    write_paste_row_with_space(&tx, &existing, &[], space_override)?;
                    update_cursor(&tx, existing.origin_device_id, existing.updated_hlc)?;
                    if existing.updated_hlc.node_id != existing.origin_device_id {
                        update_cursor(&tx, existing.updated_hlc.node_id, existing.updated_hlc)?;
                    }
                    tx.commit()?;
                    return Ok(InsertOutcome::PromotedExisting(existing));
                }
            }
        }

        // 2. Local capture dedup rules (only on fresh local captures, preserving remote IDs verbatim)
        if is_local_capture {
            if record.primary_type == PasteType::Image {
                // ±5-second local screenshot double-write suppression
                let min_ts = record.created_hlc.physical_ms.saturating_sub(5_000) as i64;
                let max_ts = record.created_hlc.physical_ms.saturating_add(5_000) as i64;
                let dup: Option<String> = tx
                    .query_row(
                        "SELECT id FROM paste_items
                         WHERE content_hash = ?1 AND primary_type = ?2
                           AND is_deleted = 0 AND local_only_deleted = 0
                           AND space_id = ?7
                           AND copied_phys_ms BETWEEN ?3 AND ?4
                           AND origin_device_id = ?5
                           AND id = (SELECT id FROM paste_items WHERE space_id = ?7
                                     AND is_deleted = 0 AND local_only_deleted = 0
                                     AND id NOT IN (SELECT item_id FROM team_staged_clips)
                                     ORDER BY copied_phys_ms DESC, copied_logical DESC, id DESC LIMIT 1)
                           AND id NOT IN (SELECT item_id FROM team_staged_clips)
                           AND COALESCE((SELECT scope FROM replica_state WHERE item_id = paste_items.id), 0) = ?6
                           AND (?6 = 0 OR EXISTS (
                               SELECT 1 FROM replica_state s WHERE s.item_id = paste_items.id
                                 AND s.circle_id = (SELECT circle_id FROM circle_state WHERE id = 1)
                           ))
                         LIMIT 1",
                        params![
                            record.content_hash.as_slice(),
                            record.primary_type.as_u8() as i64,
                            min_ts,
                            max_ts,
                            record.origin_device_id.to_hex(),
                            replication::scope_value(scope),
                            target_space_i,
                        ],
                        |r| r.get(0),
                    )
                    .optional()?;
                if dup.is_some() {
                    return Ok(InsertOutcome::SuppressedDuplicateImage);
                }
                // A late screenshot belongs at capture time. It must never move
                // another copy of the same image to the top of history.
                if !extra.history_only && extra.previous_screenshot.is_none() && record.tags.is_empty() {
                    let cutoff = record
                        .updated_hlc
                        .physical_ms
                        .saturating_sub(CONTENT_DEDUP_WINDOW_MS) as i64;
                    let dup_raw: Option<Vec<u8>> = tx
                        .query_row(
                            "SELECT record_cbor FROM paste_items
                             WHERE content_hash = ?1 AND primary_type = ?2
                               AND is_deleted = 0 AND local_only_deleted = 0
                               AND space_id = ?6
                               AND copied_phys_ms >= ?3
                               AND received_bridge = 0 AND origin_device_id = ?4
                               AND id NOT IN (SELECT item_id FROM team_staged_clips)
                               AND COALESCE((SELECT scope FROM replica_state WHERE item_id = paste_items.id), 0) = ?5
                               AND (?5 = 0 OR EXISTS (
                                   SELECT 1 FROM replica_state s WHERE s.item_id = paste_items.id
                                     AND s.circle_id = (SELECT circle_id FROM circle_state WHERE id = 1)
                               ))
                             ORDER BY copied_phys_ms DESC LIMIT 1",
                            params![
                                record.content_hash.as_slice(),
                                record.primary_type.as_u8() as i64,
                                cutoff,
                                record.origin_device_id.to_hex(),
                                replication::scope_value(scope),
                                target_space_i,
                            ],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if let Some(raw) = dup_raw {
                        let mut promoted: PasteRecord = ciborium::from_reader(raw.as_slice())
                            .map_err(|e| StorageError::Cbor(e.to_string()))?;
                        let promotion_hlc = replication::timestamp_after(record.updated_hlc, promoted.updated_hlc);
                        if let Some(mut state) = replica_state(&tx, promoted.id)? {
                            replication::promote_base(&mut state, promotion_hlc)?;
                            replication::save_state(&tx, &state)?;
                            replication::replace_live_offers(
                                &tx,
                                promoted.id,
                                record.id,
                                live_peers,
                                browser_relay_key,
                            )?;
                        }
                        promoted.updated_hlc = promotion_hlc;
                        promoted.copied_hlc = Some(Box::new(promotion_hlc));
                        write_paste_row_with_space(&tx, &promoted, local_ref_paths, space_override)?;
                        write_side_index(&tx, promoted.id, extra)?;
                        tx.execute("DELETE FROM clipboard_downloads WHERE item_id = ?1 AND kept_offline = 0", [promoted.id.to_string()])?;
                        update_cursor(&tx, promoted.origin_device_id, promoted.updated_hlc)?;
                        tx.commit()?;
                        if let Some(capture) = extra.clipboard_image_capture {
                            self.clipboard_usage.lock().expect("clipboard usage lock")
                                .finish_image_capture(capture, promoted.id);
                        }
                        return Ok(InsertOutcome::PromotedExisting(promoted));
                    }
                }
            } else if record.primary_type == PasteType::File {
                let cutoff = record
                    .updated_hlc
                    .physical_ms
                    .saturating_sub(CONTENT_DEDUP_WINDOW_MS) as i64;
                let latest_visible_id: Option<String> = tx
                    .query_row(
                        "SELECT id FROM paste_items
                         WHERE is_deleted = 0 AND local_only_deleted = 0 AND space_id = ?1
                           AND id NOT IN (SELECT item_id FROM team_staged_clips)
                         ORDER BY copied_phys_ms DESC, copied_logical DESC
                         LIMIT 1",
                        params![target_space_i],
                        |r| r.get(0),
                    )
                    .optional()?;
                let candidates: Vec<(String, Vec<u8>)> = {
                    let mut stmt = tx.prepare(
                        "SELECT id, record_cbor
                         FROM paste_items
                         WHERE content_hash = ?1 AND primary_type = ?2
                           AND is_deleted = 0 AND local_only_deleted = 0
                           AND space_id = ?6
                           AND copied_phys_ms >= ?3
                           AND received_bridge = 0 AND origin_device_id = ?4
                           AND id NOT IN (SELECT item_id FROM team_staged_clips)
                           AND COALESCE((SELECT scope FROM replica_state WHERE item_id = paste_items.id), 0) = ?5
                           AND (?5 = 0 OR EXISTS (
                               SELECT 1 FROM replica_state s WHERE s.item_id = paste_items.id
                                 AND s.circle_id = (SELECT circle_id FROM circle_state WHERE id = 1)
                           ))
                         ORDER BY copied_phys_ms DESC, copied_logical DESC",
                    )?;
                    let rows = stmt.query_map(
                        params![
                            record.content_hash.as_slice(),
                            record.primary_type.as_u8() as i64,
                            cutoff,
                            record.origin_device_id.to_hex(),
                            replication::scope_value(scope),
                            target_space_i,
                        ],
                        |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)),
                    )?;
                    rows.collect::<Result<Vec<_>, _>>()?
                };

                let mut promotable: Option<PasteRecord> = None;
                for (cand_id, raw) in candidates {
                    let existing: PasteRecord = ciborium::from_reader(raw.as_slice())
                        .map_err(|e| StorageError::Cbor(e.to_string()))?;
                    if !file_records_equivalent(&existing, record) {
                        continue;
                    }
                    let is_latest_head = latest_visible_id.as_deref() == Some(cand_id.as_str());
                    let delta_ms = record
                        .updated_hlc
                        .physical_ms
                        .abs_diff(existing.last_copied_hlc().physical_ms);
                    if is_latest_head && delta_ms <= FILE_BURST_DUP_WINDOW_MS {
                        return Ok(InsertOutcome::SuppressedDuplicateFile);
                    }
                    if promotable.is_none() && record.tags.is_empty() {
                        promotable = Some(existing);
                    }
                }

                if let Some(mut promoted) = promotable {
                    let promotion_hlc = replication::timestamp_after(record.updated_hlc, promoted.updated_hlc);
                    if let Some(mut state) = replica_state(&tx, promoted.id)? {
                        replication::promote_base(&mut state, promotion_hlc)?;
                        replication::save_state(&tx, &state)?;
                        replication::replace_live_offers(
                            &tx,
                            promoted.id,
                            record.id,
                            live_peers,
                            browser_relay_key,
                        )?;
                    }
                    promoted.updated_hlc = promotion_hlc;
                    promoted.copied_hlc = Some(Box::new(promotion_hlc));
                    write_paste_row_with_space(&tx, &promoted, local_ref_paths, space_override)?;
                    write_side_index(&tx, promoted.id, extra)?;
                    tx.execute("DELETE FROM clipboard_downloads WHERE item_id = ?1 AND kept_offline = 0", [promoted.id.to_string()])?;
                    update_cursor(&tx, promoted.origin_device_id, promoted.updated_hlc)?;
                    tx.commit()?;
                    return Ok(InsertOutcome::PromotedExisting(promoted));
                }
            } else if record.tags.is_empty()
                && !(record.otp_info.is_some() && record.expires_at_ms.is_some())
            {
                // Expiring codes were handled above. The general 24-hour text
                // window must not promote an earlier code with a different TTL.
                let cutoff = record
                    .updated_hlc
                    .physical_ms
                    .saturating_sub(CONTENT_DEDUP_WINDOW_MS) as i64;
                let dup_raw: Option<Vec<u8>> = tx
                    .query_row(
                        "SELECT record_cbor FROM paste_items
                         WHERE content_hash = ?1 AND primary_type = ?2
                           AND is_deleted = 0 AND local_only_deleted = 0
                           AND space_id = ?6
                           AND (expires_at_ms IS NULL) = ?7
                           AND copied_phys_ms >= ?3
                           AND received_bridge = 0 AND (origin_device_id = ?4 OR ?5 > 0)
                           AND id NOT IN (SELECT item_id FROM team_staged_clips)
                           AND COALESCE((SELECT scope FROM replica_state WHERE item_id = paste_items.id), 0) = ?5
                           AND (?5 = 0 OR EXISTS (
                               SELECT 1 FROM replica_state s WHERE s.item_id = paste_items.id
                                 AND s.circle_id = (SELECT circle_id FROM circle_state WHERE id = 1)
                           ))
                         ORDER BY copied_phys_ms DESC LIMIT 1",
                        params![
                            record.content_hash.as_slice(),
                            record.primary_type.as_u8() as i64,
                            cutoff,
                            record.origin_device_id.to_hex(),
                            replication::scope_value(scope),
                            target_space_i,
                            record.expires_at_ms.is_none(),
                        ],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(raw) = dup_raw {
                    let mut promoted: PasteRecord = ciborium::from_reader(raw.as_slice())
                        .map_err(|e| StorageError::Cbor(e.to_string()))?;
                    let promotion_hlc = replication::timestamp_after(record.updated_hlc, promoted.updated_hlc);
                    if let Some(mut state) = replica_state(&tx, promoted.id)? {
                        replication::promote_base(&mut state, promotion_hlc)?;
                        replication::save_state(&tx, &state)?;
                        replication::replace_live_offers(&tx, promoted.id, record.id, live_peers, browser_relay_key)?;
                    }
                    promoted.updated_hlc = promotion_hlc;
                    promoted.copied_hlc = Some(Box::new(promotion_hlc));
                    write_paste_row_with_space(&tx, &promoted, local_ref_paths, space_override)?;
                    write_side_index(&tx, promoted.id, extra)?;
                    update_cursor(&tx, promoted.origin_device_id, promoted.updated_hlc)?;
                    tx.commit()?;
                    return Ok(InsertOutcome::PromotedExisting(promoted));
                }
            }
        }

        // Team staging has no personal replica and cannot displace the user's current clipboard.
        if extra.team_only && record.primary_type.is_media_or_file()
            && !self.ensure_media_capacity(&tx, record.origin_device_id,
                extra.stored_media_bytes.unwrap_or(record.total_size_bytes), None)?
        {
            return Err(StorageError::Replication("clipboard media storage is full; free space or raise the storage limit".into()));
        }

        // Persist the audience and initial revision in the same transaction.
        let mut clipboard = None;
        let mut replaced = None;
        if is_local_capture {
            if record.primary_type.is_media_or_file() {
                let bytes = extra.stored_media_bytes.unwrap_or({
                    if local_ref_paths.is_empty() { record.total_size_bytes } else { 0 }
                });
                // Readers and the current clipboard cannot change while the eviction commits.
                clipboard = Some(self.clipboard_usage.lock().expect("clipboard usage lock"));
                if let (Some(previous), Some(usage)) = (extra.previous_screenshot, clipboard.as_deref()) {
                    // Only free the first frame's budget in the same transaction
                    // as its replacement. A failed import keeps the original.
                    if !usage.readers.contains_key(&ClipboardReadTarget::Sharing(previous)) {
                        replaced = replication::retire_screenshot(&tx, previous, record, scope, target_space_i)?;
                    }
                }
                let eviction = clipboard.as_deref().map(|usage| {
                    let replacement = extra.clipboard_image_capture
                        .filter(|capture| capture.generation == usage.generation)
                        .and_then(|capture| capture.previous);
                    (usage, replacement)
                });
                if !self.ensure_media_capacity(&tx, record.origin_device_id, bytes, eviction)? {
                    return Err(StorageError::Replication("clipboard media storage is full; free space or raise the storage limit".into()));
                }
            }
            let mut base = record.clone();
            clear_clipboard_expiry(&mut base);
            replication::save_state(&tx, &ReplicaState {
                scope,
                base,
                // No sender may observe a Work capture as an unclassified Personal revision.
                mutations: if target_space_i == SpaceId::Work.as_u8() as i64 {
                    vec![PasteMutation::SetSpace {
                        item_id: record.id,
                        space_id: SpaceId::Work,
                        hlc: record.updated_hlc,
                    }]
                } else {
                    Vec::new()
                },
            })?;
            if scope != SharingScope::Local {
                replication::replace_live_offers(&tx, record.id, record.id, live_peers, browser_relay_key)?;
            }
        }
        let record = replication::apply_pending(&tx, record.clone())?;
        write_paste_row_with_space(&tx, &record, local_ref_paths, space_override)?;
        write_side_index(&tx, record.id, extra)?;
        update_cursor(&tx, record.origin_device_id, record.updated_hlc)?;
        tx.commit()?;
        if let (Some(usage), Some(capture)) = (clipboard.as_deref_mut(), extra.clipboard_image_capture) {
            usage.finish_image_capture(capture, record.id);
        }
        Ok(match replaced {
            Some(deletion) => InsertOutcome::ReplacedScreenshot(record, deletion),
            None => InsertOutcome::Inserted(record),
        })
    }

    /// Applies a CRDT state mutation (delete tombstone, pin, tags, text edit, OCR text, space move)
    /// using Last-Write-Wins on `HlcTimestamp`. Returns `true` if state changed.
    pub fn apply_mutation(
        &self,
        mutation: &PasteMutation,
        local_only_delete: bool,
    ) -> Result<bool, StorageError> {
        self.apply_mutation_inner(mutation, local_only_delete, false)
    }

    pub fn get_item(&self, item_id: Uuid) -> Result<Option<PasteRecord>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let raw: Option<Vec<u8>> = conn
            .query_row(
                "SELECT record_cbor FROM paste_items WHERE id = ?1",
                params![item_id.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        match raw {
            Some(bytes) => Ok(Some(
                ciborium::from_reader(bytes.as_slice())
                    .map_err(|e| StorageError::Cbor(e.to_string()))?,
            )),
            None => Ok(None),
        }
    }

    /// The item as the history list would show it: not deleted, not removed from this
    /// device and not expired, with its Space. For clients that read without an engine.
    pub fn visible_item(
        &self,
        item_id: Uuid,
    ) -> Result<Option<(PasteRecord, SpaceId)>, StorageError> {
        self.get_visible_item_with_space(item_id, now_unix_ms())
    }

    /// Loads a visible (non-deleted, non-locally-deleted, unexpired) item together with its
    /// persisted `space_id`. Used when evaluating bridged-clip overlays so locally hidden or
    /// expired items never leak into Space queries.
    pub(crate) fn get_visible_item_with_space(
        &self,
        item_id: Uuid,
        now_ms: u64,
    ) -> Result<Option<(PasteRecord, SpaceId)>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let row: Option<(Vec<u8>, i64)> = conn
            .query_row(
                "SELECT record_cbor, space_id FROM paste_items
                 WHERE id = ?1
                   AND is_deleted = 0
                   AND local_only_deleted = 0
                   AND (expires_at_ms IS NULL OR expires_at_ms > ?2)",
                params![item_id.to_string(), now_ms as i64],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match row {
            Some((bytes, space_i)) => {
                let rec: PasteRecord = ciborium::from_reader(bytes.as_slice())
                    .map_err(|e| StorageError::Cbor(e.to_string()))?;
                let space = SpaceId::from_u8(space_i as u8).unwrap_or_default();
                Ok(Some((rec, space)))
            }
            None => Ok(None),
        }
    }

    /// Seed the desktop clipboard guard independently of pin order, remote history and later edits.
    pub fn latest_local_clipboard_copy(&self, local: DeviceId) -> Result<Option<HlcTimestamp>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn.prepare(
            "SELECT p.copied_phys_ms, p.copied_logical, p.record_cbor
             FROM paste_items p
             WHERE p.is_deleted = 0 AND p.local_only_deleted = 0
               AND (p.expires_at_ms IS NULL OR p.expires_at_ms > ?2)
               AND p.id NOT IN (SELECT item_id FROM team_staged_clips)
               AND (p.created_node_id = ?1 OR p.copy_override_phys_ms IS NOT NULL)
             ORDER BY p.copied_phys_ms DESC, p.copied_logical DESC, p.id DESC",
        )?;
        let mut rows = stmt.query(params![local.to_hex(), now_unix_ms() as i64])?;
        let mut latest = None;
        while let Some(row) = rows.next()? {
            let newest = HlcTimestamp::new(row.get::<_, i64>(0)?.max(0) as u64, row.get(1)?, local);
            if latest.is_some_and(|stamp| stamp >= newest) {
                break;
            }
            let raw: Vec<u8> = row.get(2)?;
            let record: PasteRecord = ciborium::from_reader(raw.as_slice())
                .map_err(|e| StorageError::Cbor(e.to_string()))?;
            let copied = record.last_copied_hlc();
            if copied.node_id == local {
                latest = latest.max(Some(copied));
            } else if record.created_hlc.node_id == local {
                latest = latest.max(Some(record.created_hlc));
            }
        }
        Ok(latest)
    }

    /// Loads a visible replica and its original copy timestamp in one snapshot.
    pub(crate) fn get_visible_live_item(
        &self, item_id: Uuid, now_ms: u64,
    ) -> Result<Option<(PasteRecord, SpaceId, HlcTimestamp)>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let row: Option<(Vec<u8>, i64, Vec<u8>)> = conn.query_row(
            "SELECT p.record_cbor, p.space_id, s.state_cbor FROM paste_items p
             JOIN replica_state s ON s.item_id = p.id WHERE p.id = ?1
               AND p.is_deleted = 0 AND p.local_only_deleted = 0
               AND (p.expires_at_ms IS NULL OR p.expires_at_ms > ?2)",
            params![item_id.to_string(), now_ms as i64],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ).optional()?;
        row.map(|(record, space, state)| {
            let record = ciborium::from_reader(record.as_slice()).map_err(|e| StorageError::Cbor(e.to_string()))?;
            let state: unisync_protocol::ReplicaState = ciborium::from_reader(state.as_slice())
                .map_err(|e| StorageError::Cbor(e.to_string()))?;
            Ok((record, SpaceId::from_u8(space as u8).unwrap_or_default(), state.base.updated_hlc))
        }).transpose()
    }

    /// Checks whether `item_id` matches a pre-built FTS5 query string (from `fts_prefix_query`),
    /// ensuring bridged-clip text search uses the exact same FTS5 semantics as SQLite history queries.
    pub(crate) fn item_matches_fts(
        &self,
        item_id: Uuid,
        fts_query: &str,
    ) -> Result<bool, StorageError> {
        if fts_query.is_empty() {
            return Ok(true);
        }
        let conn = self.conn.lock().expect("db lock");
        let matched: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM paste_fts WHERE item_id = ?1 AND paste_fts MATCH ?2)",
            params![item_id.to_string(), fts_query],
            |r| r.get(0),
        )?;
        Ok(matched)
    }

    /// Finds any stored local in-place reference path for a given blob hash.
    pub fn find_local_ref_path(
        &self,
        blob_hash: &[u8; 32],
    ) -> Result<Option<PathBuf>, StorageError> {
        Ok(self
            .local_ref_paths(blob_hash)?
            .into_iter()
            .find(|p| p.is_file()))
    }

    pub fn local_ref_paths(&self, hash: &[u8; 32]) -> Result<Vec<PathBuf>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn.prepare("SELECT path FROM component_sources WHERE hash=?1 UNION SELECT local_ref_path FROM paste_representations WHERE blob_hash=?1 AND local_ref_path IS NOT NULL")?;
        let paths = stmt
            .query_map([hash.as_slice()], |r| {
                r.get::<_, String>(0).map(PathBuf::from)
            })?
            .collect::<Result<_, _>>()?;
        Ok(paths)
    }

    /// Inspect all persisted local file references, including hidden and deleted items.
    /// The callback runs under the storage lock and must not call back into storage.
    pub fn with_local_source_paths<T>(
        &self,
        inspect: impl FnOnce(&HashSet<PathBuf>) -> T,
    ) -> Result<T, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn.prepare(
            "SELECT path FROM component_sources
             UNION SELECT local_ref_path FROM paste_representations WHERE local_ref_path IS NOT NULL",
        )?;
        let paths = stmt
            .query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))?
            .collect::<Result<HashSet<_>, _>>()?;
        Ok(inspect(&paths))
    }

    /// Rebases references inside a profile copied into a shared app container. The original
    /// database and references outside that profile are untouched.
    pub fn rebase_clipboard_profile_paths(&self, old: &Path, new: &Path) -> Result<usize, StorageError> {
        let new = new.canonicalize().unwrap_or_else(|_| new.to_path_buf());
        let mut prefixes = vec![old.to_path_buf()];
        if let Ok(resolved) = old.canonicalize() {
            if resolved != old {
                prefixes.push(resolved);
            }
        }
        let destination = format!("{}{}", new.display(), std::path::MAIN_SEPARATOR);
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction()?;
        let mut rebased = 0;
        for old in prefixes {
            if new.starts_with(&old) || old.starts_with(&new) {
                continue;
            }
            let source = format!("{}{}", old.display(), std::path::MAIN_SEPARATOR);
            tx.execute(
                "INSERT OR IGNORE INTO component_sources (item_id, hash, path)
                 SELECT item_id, hash, ?2 || substr(path, length(?1) + 1) FROM component_sources
                 WHERE substr(path, 1, length(?1)) = ?1",
                params![source, destination],
            )?;
            rebased += tx.execute(
                "DELETE FROM component_sources WHERE substr(path, 1, length(?1)) = ?1",
                [&source],
            )?;
            rebased += tx.execute(
                "UPDATE paste_representations SET local_ref_path = ?2 || substr(local_ref_path, length(?1) + 1)
                 WHERE substr(local_ref_path, 1, length(?1)) = ?1",
                params![source, destination],
            )?;
        }
        tx.commit()?;
        Ok(rebased)
    }

    pub fn remember_components(
        &self,
        item: Uuid,
        files: &[([u8; 32], PathBuf)],
    ) -> Result<(), StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction()?;
        let id = item.to_string();
        {
            let mut stmt =
                tx.prepare("INSERT OR IGNORE INTO component_sources VALUES (?1, ?2, ?3)")?;
            for (hash, path) in files {
                stmt.execute(params![id, hash.as_slice(), path.to_string_lossy()])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Registers child blob hashes for a spilled multi-file manifest so GC retains them
    /// and `may_serve_replica_blob` authorizes peers to fetch them.
    pub(crate) fn index_manifest_hashes(
        &self,
        item: Uuid,
        hashes: &[[u8; 32]],
    ) -> Result<(), StorageError> {
        if hashes.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction()?;
        let id = item.to_string();
        {
            let mut stmt = tx.prepare("INSERT OR IGNORE INTO manifest_hashes VALUES (?1, ?2)")?;
            for hash in hashes {
                stmt.execute(params![&id, hash.as_slice()])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Returns all indexed child manifest hashes belonging to an item identified by its
    /// primary bundle blob hash (used by `bundle_available` for spilled large-folder manifests).
    pub(crate) fn manifest_hashes_for_bundle(
        &self,
        bundle_hash: &[u8; 32],
    ) -> Result<Vec<[u8; 32]>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn.prepare(
            "SELECT DISTINCT m.blob_hash FROM manifest_hashes m
             JOIN paste_representations r ON r.item_id = m.item_id
             WHERE r.blob_hash = ?1",
        )?;
        let rows = stmt.query_map([bundle_hash.as_slice()], |row| row.get::<_, Vec<u8>>(0))?;
        let mut out = Vec::new();
        for row in rows {
            let bytes = row?;
            if bytes.len() == 32 {
                let mut arr = [0u8; 32];
                arr.copy_from_slice(&bytes);
                out.push(arr);
            }
        }
        Ok(out)
    }

    /// Returns true if `path` matches any locally materialized component source belonging
    /// to an item originated by a remote device (used to prevent recapturing staged remote files).
    pub(crate) fn is_remote_component_source(
        &self,
        local_device: DeviceId,
        path: &Path,
    ) -> Result<bool, StorageError> {
        // Canonicalize `target` ONCE outside the database lock; compare lexically inside the lock
        // so we never perform filesystem syscalls while holding the SQLite mutex.
        let target_canonical = normalize_path_key(path);
        let target_lexical = normalize_path_lexical(path);
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn.prepare(
            "SELECT cs.path FROM component_sources cs
             JOIN paste_items p ON p.id = cs.item_id
             WHERE p.origin_device_id != ?1",
        )?;
        let rows = stmt.query_map([local_device.to_hex()], |r| r.get::<_, String>(0))?;
        for row in rows {
            let stored = row?;
            let stored_norm = normalize_path_lexical(Path::new(&stored));
            if stored_norm == target_canonical
                || stored_norm.starts_with(&target_canonical)
                || stored_norm == target_lexical
                || stored_norm.starts_with(&target_lexical)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Queries visible (non-deleted, non-expired) clipboard history with FTS5 prefix search,
    /// tag, type, Smart Lens, active OTP, and pin filters (backward-compatible entrypoint).
    pub fn search_items(&self, filter: &SearchFilter) -> Result<Vec<PasteRecord>, StorageError> {
        self.search_items_extended(&ShelfSearchFilter::from(filter))
    }

    /// Extended query supporting Device Tab scoping (`origin_device_id`), UniSync Spaces (`space_id`),
    /// and index-backed `SortOrder::ChronologicalOnly` with `CD-14` active-OTP Slot-1 promotion.
    pub fn search_items_extended(
        &self,
        filter: &ShelfSearchFilter,
    ) -> Result<Vec<PasteRecord>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let now_u64 = now_unix_ms();
        let now = now_u64 as i64;
        let (sql, bindings, post_filter_lens, limit, offset, has_fts) =
            build_search_sql_and_bindings(filter, now);

        let mut stmt = conn.prepare(&sql)?;
        let refs: Vec<(&str, &dyn rusqlite::ToSql)> = bindings
            .iter()
            .map(|(k, v)| (*k, v as &dyn rusqlite::ToSql))
            .collect();

        let rows = stmt.query_map(refs.as_slice(), |r| r.get::<_, Vec<u8>>(0))?;
        let mut out = Vec::new();
        let mut skipped = 0usize;
        for row in rows {
            let bytes = row?;
            let rec: PasteRecord = ciborium::from_reader(bytes.as_slice())
                .map_err(|e| StorageError::Cbor(e.to_string()))?;
            if let Some(target_lens) = post_filter_lens {
                if crate::smart::classify_smart_lens(&rec) != target_lens {
                    continue;
                }
                if skipped < offset {
                    skipped += 1;
                    continue;
                }
                out.push(rec);
                if out.len() >= limit {
                    break;
                }
            } else {
                out.push(rec);
            }
        }

        // CD-14 Slot-1 active-OTP parity in Quick Shelf / Copied Stack without disturbing
        // SQLite's covering-index ORDER BY (zero temp B-tree sort!).
        if filter.sort_order == SortOrder::ChronologicalOnly && offset == 0 && !out.is_empty() {
            let is_active_otp = |r: &PasteRecord| {
                r.otp_info.is_some() && r.expires_at_ms.is_none_or(|exp| exp > now_u64)
            };
            let has_otp_in_page = out.iter().any(is_active_otp);
            if !has_otp_in_page && filter_allows_cd14_otp_promotion(filter, has_fts) {
                if let Some(rec) = query_top_active_otp_in_conn(
                    &conn,
                    now,
                    filter.space_id,
                    filter.origin_device_id,
                )? {
                    if is_active_otp(&rec) && !out.iter().any(|existing| existing.id == rec.id) {
                        out.insert(0, rec);
                        if out.len() > limit {
                            out.truncate(limit);
                        }
                    }
                }
            }

            if out.iter().any(is_active_otp) {
                let mut otps = Vec::new();
                let mut rest = Vec::with_capacity(out.len());
                for rec in out {
                    if is_active_otp(&rec) {
                        otps.push(rec);
                    } else {
                        rest.push(rec);
                    }
                }
                otps.extend(rest);
                out = otps;
            }
        }

        Ok(out)
    }

    /// Per-device `(device, matching items, matching pinned items)` for `filter`, counted by
    /// SQLite without loading any record. Lenses such as Notes use the stored classification.
    /// Returns `None` for lenses that still require record filtering. Limit, offset and
    /// ordering are ignored.
    pub fn search_device_counts(
        &self,
        filter: &ShelfSearchFilter,
    ) -> Result<Option<Vec<DeviceSearchCount>>, StorageError> {
        let base = build_search_base_clause(filter, now_unix_ms() as i64);
        if base.post_filter_lens.is_some() {
            return Ok(None);
        }
        let sql = format!(
            "SELECT p.origin_device_id, COUNT(*), SUM(p.is_pinned) FROM paste_items p {}WHERE {} GROUP BY p.origin_device_id",
            base.joins,
            base.conditions.join(" AND ")
        );
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn.prepare(&sql)?;
        let refs: Vec<(&str, &dyn rusqlite::ToSql)> = base
            .bindings
            .iter()
            .map(|(k, v)| (*k, v as &dyn rusqlite::ToSql))
            .collect();
        let rows = stmt.query_map(refs.as_slice(), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (device, total, pinned) = row?;
            let device =
                DeviceId::from_hex(&device).map_err(|e| StorageError::Corrupt(e.to_string()))?;
            out.push((device, total.max(0) as usize, pinned.max(0) as usize));
        }
        Ok(Some(out))
    }

    /// Keyset-paginated clipboard history query returning a deterministic [`HistoryPage`]
    /// (`items`, `next_cursor`, `has_more`, and optional `total_count`).
    ///
    /// Uses `(is_pinned DESC, copied_phys_ms DESC, copied_logical DESC, id DESC)` for
    /// `SortOrder::PinnedFirst` and `(copied_phys_ms DESC, copied_logical DESC, id DESC)` for
    /// `SortOrder::ChronologicalOnly`, avoiding offset drift under concurrent inserts, promotions,
    /// deletions, and expirations.
    pub fn search_items_page(
        &self,
        filter: &ShelfSearchFilter,
        cursor: Option<&HistoryCursor>,
        include_total: bool,
    ) -> Result<HistoryPage, StorageError> {
        let now_u64 = now_unix_ms();
        let limit = if filter.limit == 0 {
            60
        } else {
            filter.limit.min(500)
        } as usize;
        let (raw, extra_otp) =
            self.search_items_page_raw_at(filter, cursor, limit, include_total, now_u64, true)?;
        Ok(finalize_history_page(
            raw.items,
            limit,
            filter.sort_order,
            cursor,
            raw.skipped_promoted_otp,
            extra_otp,
            now_u64,
            raw.total_count,
        ))
    }

    /// Internal raw keyset scan used by `UniSyncEngine::search_page` when merging active
    /// bridged-grant overlays before final truncation, CD-14 OTP promotion, and cursor emission.
    pub(crate) fn search_items_page_raw_at(
        &self,
        filter: &ShelfSearchFilter,
        cursor: Option<&HistoryCursor>,
        limit: usize,
        include_total: bool,
        now_u64: u64,
        fetch_cd14_otp: bool,
    ) -> Result<(RawStoragePage, Option<PasteRecord>), StorageError> {
        if let Some(c) = cursor {
            c.validate_for_sort_order(filter.sort_order)?;
        }
        let limit = limit.clamp(1, 500);
        let conn = self.conn.lock().expect("db lock");
        let now = now_u64 as i64;
        let promoted_skip_id = cursor.and_then(|c| c.promoted_otp_id);

        // Fetch `limit + 1` rows (plus 1 extra slot if skipping a previously promoted OTP ID)
        // so `has_more` is exact in a single query.
        let sql_limit = limit + 1 + usize::from(promoted_skip_id.is_some());
        let plan = build_search_page_sql_and_bindings(filter, cursor, sql_limit, now);

        let mut fetched = Vec::with_capacity(limit + 1);
        let mut skipped_promoted_otp = false;
        let mut single_pass_total: Option<usize> = None;

        {
            let mut stmt = conn.prepare(&plan.sql)?;
            let refs: Vec<(&str, &dyn rusqlite::ToSql)> = plan
                .bindings
                .iter()
                .map(|(k, v)| (*k, v as &dyn rusqlite::ToSql))
                .collect();
            let rows = stmt.query_map(refs.as_slice(), |r| r.get::<_, Vec<u8>>(0))?;

            if let Some(target_lens) = plan.post_filter_lens {
                // On page 0 with `include_total`, scan the full candidate set once to both
                // collect the first `limit + 1` matches and compute the exact total count.
                let count_in_same_pass = include_total && cursor.is_none();
                let mut matched_total = 0usize;
                for row in rows {
                    let bytes = row?;
                    let rec: PasteRecord = ciborium::from_reader(bytes.as_slice())
                        .map_err(|e| StorageError::Cbor(e.to_string()))?;
                    if crate::smart::classify_smart_lens(&rec) != target_lens {
                        continue;
                    }
                    if count_in_same_pass {
                        matched_total += 1;
                    }
                    if promoted_skip_id == Some(rec.id) {
                        if fetched.len() < limit {
                            skipped_promoted_otp = true;
                        }
                        continue;
                    }
                    if fetched.len() <= limit {
                        fetched.push(rec);
                        if !count_in_same_pass && fetched.len() > limit {
                            break;
                        }
                    }
                }
                if count_in_same_pass {
                    single_pass_total = Some(matched_total);
                }
            } else {
                for row in rows {
                    let bytes = row?;
                    let rec: PasteRecord = ciborium::from_reader(bytes.as_slice())
                        .map_err(|e| StorageError::Cbor(e.to_string()))?;
                    if promoted_skip_id == Some(rec.id) {
                        if fetched.len() < limit {
                            skipped_promoted_otp = true;
                        }
                        continue;
                    }
                    if fetched.len() <= limit {
                        fetched.push(rec);
                    }
                }
            }
        }

        let total_count = if !include_total {
            None
        } else if let Some(counted) = single_pass_total {
            Some(counted)
        } else if let Some(target_lens) = plan.post_filter_lens {
            // Cursor page with explicit `include_total = true` on a regex lens: count from
            // the unfiltered-by-cursor base query under the same DB lock & `now` snapshot.
            let base = build_search_base_clause(filter, now);
            let mut count_sql = format!("SELECT p.record_cbor FROM paste_items p {}", base.joins);
            count_sql.push_str("WHERE ");
            count_sql.push_str(&base.conditions.join(" AND "));
            let mut stmt = conn.prepare(&count_sql)?;
            let refs: Vec<(&str, &dyn rusqlite::ToSql)> = base
                .bindings
                .iter()
                .map(|(k, v)| (*k, v as &dyn rusqlite::ToSql))
                .collect();
            let rows = stmt.query_map(refs.as_slice(), |r| r.get::<_, Vec<u8>>(0))?;
            let mut total = 0usize;
            for row in rows {
                let bytes = row?;
                let rec: PasteRecord = ciborium::from_reader(bytes.as_slice())
                    .map_err(|e| StorageError::Cbor(e.to_string()))?;
                if crate::smart::classify_smart_lens(&rec) == target_lens {
                    total += 1;
                }
            }
            Some(total)
        } else {
            let (count_sql, count_bindings) = build_search_count_sql_and_bindings(filter, now);
            let mut stmt = conn.prepare(&count_sql)?;
            let refs: Vec<(&str, &dyn rusqlite::ToSql)> = count_bindings
                .iter()
                .map(|(k, v)| (*k, v as &dyn rusqlite::ToSql))
                .collect();
            let count: i64 = stmt.query_row(refs.as_slice(), |r| r.get(0))?;
            Some(count.max(0) as usize)
        };

        let extra_otp = if fetch_cd14_otp
            && filter.sort_order == SortOrder::ChronologicalOnly
            && cursor.is_none()
            && !fetched.is_empty()
            && filter_allows_cd14_otp_promotion(filter, plan.has_fts)
        {
            let is_active_otp = |r: &PasteRecord| {
                r.otp_info.is_some() && r.expires_at_ms.is_none_or(|exp| exp > now_u64)
            };
            let has_otp_in_page = fetched.iter().take(limit).any(is_active_otp);
            if has_otp_in_page {
                None
            } else {
                query_top_active_otp_in_conn(
                    &conn,
                    now,
                    filter.space_id,
                    filter.origin_device_id,
                )?
            }
        } else {
            None
        };

        Ok((
            RawStoragePage {
                items: fetched,
                skipped_promoted_otp,
                total_count,
                has_fts: plan.has_fts,
            },
            extra_otp,
        ))
    }

    /// Queries the single newest active unexpired OTP matching optional `space_id` / `origin_device_id`.
    pub(crate) fn top_active_otp_at(
        &self,
        now_ms: u64,
        space_id: Option<SpaceId>,
        origin_device_id: Option<DeviceId>,
    ) -> Result<Option<PasteRecord>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        query_top_active_otp_in_conn(&conn, now_ms as i64, space_id, origin_device_id)
    }

    /// Returns SQLite's `EXPLAIN QUERY PLAN` detail lines for [`Self::search_items_extended`]
    /// to assert covering-index scans and zero temp B-tree sorts in tests/diagnostics.
    pub fn explain_search_query_plan(
        &self,
        filter: &ShelfSearchFilter,
    ) -> Result<Vec<String>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let now = now_unix_ms() as i64;
        let (sql, bindings, _, _, _, _) = build_search_sql_and_bindings(filter, now);
        let explain_sql = format!("EXPLAIN QUERY PLAN {sql}");
        let mut stmt = conn.prepare(&explain_sql)?;
        let refs: Vec<(&str, &dyn rusqlite::ToSql)> = bindings
            .iter()
            .map(|(k, v)| (*k, v as &dyn rusqlite::ToSql))
            .collect();
        let rows = stmt.query_map(refs.as_slice(), |r| r.get::<_, String>(3))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Returns SQLite's `EXPLAIN QUERY PLAN` detail lines for [`Self::search_items_page`]
    /// (both unpaged and keyset-cursor paged) to assert covering-index scans and zero temp B-tree sorts.
    pub fn explain_search_page_query_plan(
        &self,
        filter: &ShelfSearchFilter,
        cursor: Option<&HistoryCursor>,
    ) -> Result<Vec<String>, StorageError> {
        if let Some(c) = cursor {
            c.validate_for_sort_order(filter.sort_order)?;
        }
        let conn = self.conn.lock().expect("db lock");
        let now = now_unix_ms() as i64;
        let limit = if filter.limit == 0 {
            60
        } else {
            filter.limit.min(500)
        } as usize;
        let sql_limit = limit + 1 + usize::from(cursor.and_then(|c| c.promoted_otp_id).is_some());
        let plan = build_search_page_sql_and_bindings(filter, cursor, sql_limit, now);
        let explain_sql = format!("EXPLAIN QUERY PLAN {}", plan.sql);
        let mut stmt = conn.prepare(&explain_sql)?;
        let refs: Vec<(&str, &dyn rusqlite::ToSql)> = plan
            .bindings
            .iter()
            .map(|(k, v)| (*k, v as &dyn rusqlite::ToSql))
            .collect();
        let rows = stmt.query_map(refs.as_slice(), |r| r.get::<_, String>(3))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Zero-CBOR index-only per-device activity summary (`swarm-01` §6.2) for Quick Shelf tab scoring.
    pub fn device_activity_summary(
        &self,
        now_ms: u64,
        space_id: Option<SpaceId>,
    ) -> Result<Vec<DeviceActivityRow>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let cutoff_24h = now_ms.saturating_sub(86_400_000) as i64;
        let now = now_ms as i64;
        let mut out = Vec::new();

        if let Some(space) = space_id {
            let mut stmt = conn.prepare(
                "SELECT
                    p.origin_device_id,
                    COUNT(*) AS total_clips,
                    SUM(CASE WHEN p.copied_phys_ms >= ?1 THEN 1 ELSE 0 END) AS clips_24h,
                    MAX(p.copied_phys_ms) AS last_clip_ms,
                    MAX(CASE WHEN p.is_otp = 1 THEN 1 ELSE 0 END) AS has_active_otp
                 FROM paste_items p
                 WHERE p.is_deleted = 0
                   AND p.local_only_deleted = 0
                   AND p.space_id = ?3
                   AND (p.expires_at_ms IS NULL OR p.expires_at_ms > ?2)
                 GROUP BY p.origin_device_id
                 ORDER BY last_clip_ms DESC, p.origin_device_id ASC",
            )?;
            let rows = stmt.query_map(params![cutoff_24h, now, space.as_u8() as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?;
            for row in rows {
                let (dev_hex, total, c24, last_ms, otp) = row?;
                let device_id = DeviceId::from_hex(&dev_hex)
                    .map_err(|e| StorageError::Corrupt(e.to_string()))?;
                out.push(DeviceActivityRow {
                    device_id,
                    total_clips: total.max(0) as usize,
                    clips_24h: c24.max(0) as usize,
                    last_clip_ms: last_ms.max(0) as u64,
                    has_active_otp: otp != 0,
                });
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT
                    p.origin_device_id,
                    COUNT(*) AS total_clips,
                    SUM(CASE WHEN p.copied_phys_ms >= ?1 THEN 1 ELSE 0 END) AS clips_24h,
                    MAX(p.copied_phys_ms) AS last_clip_ms,
                    MAX(CASE WHEN p.is_otp = 1 THEN 1 ELSE 0 END) AS has_active_otp
                 FROM paste_items p
                 WHERE p.is_deleted = 0
                   AND p.local_only_deleted = 0
                   AND (p.expires_at_ms IS NULL OR p.expires_at_ms > ?2)
                 GROUP BY p.origin_device_id
                 ORDER BY last_clip_ms DESC, p.origin_device_id ASC",
            )?;
            let rows = stmt.query_map(params![cutoff_24h, now], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?;
            for row in rows {
                let (dev_hex, total, c24, last_ms, otp) = row?;
                let device_id = DeviceId::from_hex(&dev_hex)
                    .map_err(|e| StorageError::Corrupt(e.to_string()))?;
                out.push(DeviceActivityRow {
                    device_id,
                    total_clips: total.max(0) as usize,
                    clips_24h: c24.max(0) as usize,
                    last_clip_ms: last_ms.max(0) as u64,
                    has_active_otp: otp != 0,
                });
            }
        }
        Ok(out)
    }

    /// Zero-CBOR cross-device FTS5 hit count query (`swarm-01` §6.2) powering the Quick Shelf
    /// `"Found N clips on other devices — Press Tab to Search All"` escape hatch.
    pub fn search_device_hit_counts(
        &self,
        query: &str,
        paste_type: Option<PasteType>,
        space_id: Option<SpaceId>,
        now_ms: u64,
    ) -> Result<Vec<(DeviceId, usize)>, StorageError> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let fts_q = build_fts_prefix_query(query);
        let (predicate, search) = if fts_q.is_empty() {
            ("instr(f.search_text, :fts) > 0", query.to_owned())
        } else {
            ("paste_fts MATCH :fts", fts_q)
        };
        let conn = self.conn.lock().expect("db lock");
        let mut sql = format!(
            "SELECT p.origin_device_id, COUNT(*) AS hit_count
             FROM paste_fts f
             JOIN paste_items p ON p.id = f.item_id
             WHERE {predicate}
               AND p.is_deleted = 0
               AND p.local_only_deleted = 0
               AND (p.expires_at_ms IS NULL OR p.expires_at_ms > :now_ms)",
        );
        let mut bindings: Vec<(&str, rusqlite::types::Value)> = vec![
            (":fts", search.into()),
            (":now_ms", (now_ms as i64).into()),
        ];
        if let Some(pt) = paste_type {
            sql.push_str(" AND p.primary_type = :ptype");
            bindings.push((":ptype", (pt.as_u8() as i64).into()));
        }
        if let Some(space) = space_id {
            sql.push_str(" AND p.space_id = :space_id");
            bindings.push((":space_id", (space.as_u8() as i64).into()));
        }
        sql.push_str(" GROUP BY p.origin_device_id ORDER BY hit_count DESC, p.origin_device_id ASC");

        let refs: Vec<(&str, &dyn rusqlite::ToSql)> = bindings
            .iter()
            .map(|(k, v)| (*k, v as &dyn rusqlite::ToSql))
            .collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(refs.as_slice(), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (dev_hex, count) = row?;
            let device_id =
                DeviceId::from_hex(&dev_hex).map_err(|e| StorageError::Corrupt(e.to_string()))?;
            out.push((device_id, count.max(0) as usize));
        }
        Ok(out)
    }

    /// Returns the most recent visible (non-deleted, non-expired) clipboard items.
    pub fn list_recent(&self, limit: u32) -> Result<Vec<PasteRecord>, StorageError> {
        self.search_items(&SearchFilter {
            limit,
            ..Default::default()
        })
    }

    /// Returns all currently active (non-deleted, non-expired) OTP items ordered by recency.
    pub fn list_active_otps(&self) -> Result<Vec<PasteRecord>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let now = now_unix_ms() as i64;
        let mut stmt = conn.prepare(
            "SELECT record_cbor FROM paste_items
             WHERE is_deleted = 0 AND local_only_deleted = 0
               AND is_otp = 1
               AND (expires_at_ms IS NULL OR expires_at_ms > ?1)
             ORDER BY copied_phys_ms DESC, copied_logical DESC, id DESC
             LIMIT 100",
        )?;
        let rows = stmt.query_map(params![now], |r| r.get::<_, Vec<u8>>(0))?;
        let mut out = Vec::new();
        for row in rows {
            let bytes = row?;
            let rec: PasteRecord = ciborium::from_reader(bytes.as_slice())
                .map_err(|e| StorageError::Cbor(e.to_string()))?;
            if rec.otp_info.is_some() {
                out.push(rec);
            }
        }
        Ok(out)
    }

    /// Computes active (non-deleted, non-expired) item counts by `PasteType` and `SmartLens`.
    pub fn count_summary(&self) -> Result<StorageCountSummary, StorageError> {
        self.count_summary_in_space(None)
    }

    pub fn count_summary_in_space(&self, space: Option<SpaceId>) -> Result<StorageCountSummary, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let now = now_unix_ms() as i64;
        let mut stmt = conn.prepare(
            "SELECT primary_type, is_pinned, is_otp, COALESCE(smart_lens, clipboard_lens(record_cbor)), COUNT(*) FROM paste_items
             WHERE is_deleted = 0 AND local_only_deleted = 0
               AND (expires_at_ms IS NULL OR expires_at_ms > ?1)
               AND (?2 IS NULL OR space_id = ?2)
             GROUP BY 1, 2, 3, 4",
        )?;
        let rows = stmt.query_map(params![now, space.map(|id| id.as_u8())], |r| {
            Ok((r.get::<_, u8>(0)?, r.get::<_, bool>(1)?, r.get::<_, bool>(2)?, r.get::<_, Option<String>>(3)?, r.get::<_, i64>(4)? as usize))
        })?;
        let mut summary = StorageCountSummary::default();
        for lens in SmartLens::ALL {
            summary.by_smart_lens.insert(lens, 0);
        }
        for row in rows {
            let (kind, pinned, otp, lens, count) = row?;
            summary.total += count;
            if pinned {
                summary.pinned += count;
            }
            if otp {
                summary.active_otps += count;
            }
            if let Some(kind) = PasteType::from_u8(kind) {
                *summary.by_type.entry(kind).or_insert(0) += count;
            }
            if let Some(lens) = lens.as_deref().and_then(SmartLens::from_str_loose) {
                *summary.by_smart_lens.entry(lens).or_insert(0) += count;
            }
        }
        Ok(summary)
    }

    /// Returns the clips whose OTP badge has expired. Their contents are retained.
    pub(crate) fn expired_otp_badges(&self, now_ms: u64) -> Result<Vec<Uuid>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn.prepare(
            "SELECT record_cbor FROM paste_items
             WHERE is_otp = 1 AND is_deleted = 0 AND local_only_deleted = 0
               AND (expires_at_ms IS NULL OR expires_at_ms <= ?1)",
        )?;
        let mut rows = stmt.query([now_ms as i64])?;
        let mut expired = Vec::new();
        while let Some(row) = rows.next()? {
            let raw = row
                .get_ref(0)?
                .as_blob()
                .map_err(|error| StorageError::Corrupt(error.to_string()))?;
            let mut record: PasteRecord = ciborium::from_reader(raw)
                .map_err(|error| StorageError::Cbor(error.to_string()))?;
            crate::otp::protect_clipboard_otp(&mut record);
            if record
                .otp_info
                .and_then(|otp| otp.badge_expires_at_ms)
                .is_some_and(|deadline| deadline <= now_ms)
            {
                expired.push(record.id);
            }
        }
        Ok(expired)
    }

    /// Purges all items whose `expires_at_ms <= now_ms` (including ephemeral OTPs) from SQLite,
    /// FTS5, and replication state, returning `(item_id, is_otp)` for each purged item.
    pub fn purge_expired_items(&self, now_ms: u64) -> Result<Vec<(Uuid, bool)>, StorageError> {
        Ok(self.purge_expired_items_with_blobs(now_ms)?.expired)
    }

    pub(crate) fn purge_expired_items_with_blobs(&self, now_ms: u64) -> Result<GcOutcome, StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction()?;
        let expired_rows: Vec<(String, bool)> = {
            let mut stmt = tx.prepare(
                "SELECT id, is_otp != 0 FROM paste_items
                 WHERE expires_at_ms <= ?1 AND is_pinned = 0
                   AND ((is_otp != 0 AND received_bridge = 0)
                        OR NOT EXISTS (SELECT 1 FROM item_tags WHERE item_id = paste_items.id))
                   AND NOT EXISTS (SELECT 1 FROM clipboard_downloads
                                   WHERE item_id = paste_items.id AND kept_offline = 1)",
            )?;
            let rows = stmt.query_map(params![now_ms as i64], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        if expired_rows.is_empty() {
            return Ok(GcOutcome { expired: Vec::new(), orphaned: Vec::new() });
        }

        let mut purged = Vec::with_capacity(expired_rows.len());
        let mut orphaned = Vec::new();
        for (id_str, is_otp) in expired_rows {
            {
                let mut query = tx.prepare("SELECT blob_hash FROM item_blob_hashes WHERE item_id = ?1")?;
                let hashes = query.query_map([&id_str], |row| row.get::<_, Vec<u8>>(0))?;
                for hash in hashes {
                    if let Ok(hash) = hash?.try_into() {
                        orphaned.push(hash);
                    }
                }
            }
            tx.execute("DELETE FROM paste_items WHERE id = ?1", params![&id_str])?;
            if let Ok(uuid) = Uuid::parse_str(&id_str) {
                purged.push((uuid, is_otp));
            }
        }
        replication::prune_evicted_replicas(&tx)?;
        tx.commit()?;
        Ok(GcOutcome { expired: purged, orphaned })
    }

    pub(crate) fn with_unreferenced_blob<T>(
        &self, hash: &[u8; 32], local_device: Option<DeviceId>, delete: impl FnOnce() -> T,
    ) -> Result<Option<T>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        Ok((!has_blob_owner(&conn, hash, local_device)?).then(delete))
    }

    /// Returns per-origin highest observed HLC cursors for causal reconnect catch-up (`SyncSummary`).
    pub fn get_sync_cursors(&self) -> Result<Vec<(DeviceId, HlcTimestamp)>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn.prepare(
            "SELECT origin_device_id, max_phys_ms, max_logical, max_node_id FROM peer_cursors",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (origin_hex, phys, log, node_hex) = row?;
            let origin = DeviceId::from_hex(&origin_hex)
                .map_err(|e| StorageError::Corrupt(e.to_string()))?;
            let node = DeviceId::from_hex(&node_hex)
                .map_err(|e| StorageError::Corrupt(e.to_string()))?;
            out.push((origin, HlcTimestamp::new(phys as u64, log as u32, node)));
        }
        Ok(out)
    }

    /// Returns all records (including tombstones!) newer than the peer's cursor summary for full causal catch-up.
    pub fn items_newer_than(
        &self,
        peer_cursors: &[(DeviceId, HlcTimestamp)],
        max_items: u32,
    ) -> Result<Vec<PasteRecord>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn.prepare(
            "SELECT record_cbor FROM paste_items
             WHERE local_only_deleted = 0 AND EXISTS (
                 SELECT 1 FROM replica_state s WHERE s.item_id = paste_items.id
                   AND s.scope = 2 AND s.circle_id = (SELECT circle_id FROM circle_state WHERE id = 1)
             )
             ORDER BY updated_phys_ms ASC, updated_logical ASC",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, Vec<u8>>(0))?;
        let mut out = Vec::new();
        for row in rows {
            let bytes = row?;
            let rec: PasteRecord = ciborium::from_reader(bytes.as_slice())
                .map_err(|e| StorageError::Cbor(e.to_string()))?;
            let peer_seen = peer_cursors
                .iter()
                .find(|(d, _)| *d == rec.origin_device_id)
                .map(|(_, hlc)| *hlc);
            let is_newer = match peer_seen {
                None => true,
                Some(seen) => rec.updated_hlc > seen,
            };
            if is_newer {
                out.push(rec);
                if out.len() >= max_items as usize {
                    break;
                }
            }
        }
        Ok(out)
    }

    pub(crate) fn peer_contact(&self, circle: unisync_protocol::CircleId, peer: DeviceId) -> Result<Option<String>, StorageError> {
        let key = format!("contact/{circle}/{peer}");
        self.read_config(&key)
    }

    pub(crate) fn save_peer_contact(&self, circle: unisync_protocol::CircleId, peer: DeviceId, value: &str) -> Result<(), StorageError> {
        let key = format!("contact/{circle}/{peer}");
        self.write_config(&key, value)
    }

    pub(crate) fn read_config(&self, key: &str) -> Result<Option<String>, StorageError> {
        Ok(self.conn.lock().expect("db lock").query_row(
            "SELECT value FROM kv_config WHERE key = ?1", [key], |row| row.get(0),
        ).optional()?)
    }

    pub(crate) fn write_config(&self, key: &str, value: &str) -> Result<(), StorageError> {
        self.conn.lock().expect("db lock").execute(
            "INSERT INTO kv_config (key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key,value],
        )?;
        Ok(())
    }

    pub(crate) fn queue_clipboard_download(&self, item_id: Uuid) -> Result<(), StorageError> {
        self.conn.lock().expect("db lock").execute(
            "INSERT OR IGNORE INTO clipboard_downloads (item_id, next_attempt_ms)
             SELECT id, ?2 FROM paste_items WHERE id = ?1 AND is_deleted = 0 AND local_only_deleted = 0",
            params![item_id.to_string(), now_unix_ms() as i64],
        )?;
        Ok(())
    }

    pub(crate) fn next_clipboard_download(&self) -> Result<Option<(Uuid, u32)>, StorageError> {
        let row: Option<(String, u32)> = self.conn.lock().expect("db lock").query_row(
            "SELECT d.item_id, d.attempts FROM clipboard_downloads d
             JOIN paste_items p ON p.id = d.item_id
             WHERE d.next_attempt_ms <= ?1 AND p.is_deleted = 0 AND p.local_only_deleted = 0
             ORDER BY d.next_attempt_ms, d.item_id LIMIT 1",
            [now_unix_ms() as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?;
        row.map(|(id, attempts)| Ok((Uuid::parse_str(&id).map_err(|e| StorageError::Cbor(e.to_string()))?, attempts)))
            .transpose()
    }

    pub(crate) fn retry_clipboard_download(&self, item: Uuid, attempts: u32) -> Result<(), StorageError> {
        let retry = now_unix_ms() as i64 + (2_000i64 << attempts.min(7));
        self.conn.lock().expect("db lock").execute(
            "UPDATE clipboard_downloads SET next_attempt_ms = ?2, attempts = ?3
             WHERE item_id = ?1 AND next_attempt_ms IS NOT NULL",
            params![item.to_string(), retry, attempts.saturating_add(1)],
        )?;
        Ok(())
    }

    pub(crate) fn wake_clipboard_downloads(&self) -> Result<(), StorageError> {
        self.conn.lock().expect("db lock").execute(
            "UPDATE clipboard_downloads SET next_attempt_ms = ?1
             WHERE next_attempt_ms > ?1 AND next_attempt_ms < ?2",
            params![now_unix_ms() as i64, i64::MAX],
        )?;
        Ok(())
    }

    pub(crate) fn defer_clipboard_download_for_policy(&self, item: Uuid) -> Result<(), StorageError> {
        self.conn.lock().expect("db lock").execute(
            "UPDATE clipboard_downloads SET next_attempt_ms = ?2
             WHERE item_id = ?1 AND kept_offline = 0 AND cached_bytes = 0",
            params![item.to_string(), i64::MAX],
        )?;
        Ok(())
    }

    pub(crate) fn requeue_policy_clipboard_downloads(&self) -> Result<(), StorageError> {
        self.conn.lock().expect("db lock").execute(
            "UPDATE clipboard_downloads SET next_attempt_ms = ?1, attempts = 0
             WHERE (next_attempt_ms = ?2 OR next_attempt_ms IS NULL) AND kept_offline = 0 AND cached_bytes = 0",
            params![now_unix_ms() as i64, i64::MAX],
        )?;
        Ok(())
    }

    pub(crate) fn finish_clipboard_download(&self, item: Uuid, kept: bool, bytes: u64) -> Result<bool, StorageError> {
        let changed = self.conn.lock().expect("db lock").execute(
            "INSERT INTO clipboard_downloads (item_id, kept_offline, cached_bytes)
             SELECT id, ?2, ?3 FROM paste_items WHERE id = ?1 AND is_deleted = 0 AND local_only_deleted = 0
             ON CONFLICT(item_id) DO UPDATE SET next_attempt_ms = NULL,
                kept_offline = MAX(clipboard_downloads.kept_offline, excluded.kept_offline),
                cached_bytes = MAX(clipboard_downloads.cached_bytes, excluded.cached_bytes)",
            params![item.to_string(), kept, bytes.min(i64::MAX as u64) as i64],
        )?;
        Ok(changed > 0)
    }

    pub(crate) fn is_clipboard_download_kept(&self, item: Uuid) -> Result<bool, StorageError> {
        Ok(self.conn.lock().expect("db lock").query_row(
            "SELECT kept_offline FROM clipboard_downloads WHERE item_id = ?1",
            [item.to_string()], |row| row.get(0),
        ).optional()?.unwrap_or(false))
    }

    /// Bind the capture ticket to the same visible bytes even if a concurrent edit arrives.
    pub fn set_clipboard_description(
        &self,
        item: Uuid,
        hash: [u8; 32],
        description: Option<&str>,
    ) -> Result<bool, StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction()?;
        let id = item.to_string();
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM paste_items WHERE id = ?1 AND content_hash = ?2
             AND is_deleted = 0 AND local_only_deleted = 0 AND (expires_at_ms IS NULL OR expires_at_ms > ?3))",
            params![&id, hash.as_slice(), now_unix_ms() as i64], |r| r.get::<_, bool>(0)
        )? {
            return Ok(false);
        }
        if let Some(text) = description {
            tx.execute("INSERT OR REPLACE INTO clipboard_descriptions VALUES (?1, ?2)", params![id, text])?;
        } else {
            tx.execute("DELETE FROM clipboard_descriptions WHERE item_id = ?1", [id])?;
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn clipboard_description(&self, item: Uuid) -> Result<Option<String>, StorageError> {
        Ok(self.conn.lock().expect("db lock").query_row(
            "SELECT description FROM clipboard_descriptions d JOIN paste_items p ON p.id = d.item_id
             WHERE p.id = ?1 AND is_deleted = 0 AND local_only_deleted = 0
             AND (expires_at_ms IS NULL OR expires_at_ms > ?2)",
            params![item.to_string(), now_unix_ms() as i64], |r| r.get(0)
        ).optional()?)
    }

    pub fn is_clipboard_item_visible(&self, item: Uuid) -> Result<bool, StorageError> {
        Ok(self.conn.lock().expect("db lock").query_row(
            "SELECT EXISTS(
                SELECT 1 FROM paste_items
                WHERE id = ?1 AND is_deleted = 0 AND local_only_deleted = 0
                  AND (expires_at_ms IS NULL OR expires_at_ms > ?2)
            )",
            params![item.to_string(), now_unix_ms() as i64],
            |row| row.get(0),
        )?)
    }

    /// An explicit file send can include a locally saved screenshot. Team drafts,
    /// temporary received bridges and expired clips cannot be forwarded.
    pub(crate) fn explicit_share_space(
        &self,
        item: Uuid,
        platform: unisync_protocol::PlatformKind,
    ) -> Result<Option<SpaceId>, StorageError> {
        let row: Option<(u8, Option<i64>)> = self.conn.lock().expect("db lock").query_row(
            "SELECT p.space_id, s.scope FROM paste_items p
             LEFT JOIN replica_state s ON s.item_id = p.id
             WHERE p.id = ?1 AND p.is_deleted = 0 AND p.local_only_deleted = 0
               AND p.received_bridge = 0 AND p.is_otp = 0
               AND (p.expires_at_ms IS NULL OR p.expires_at_ms > ?2)
               AND NOT EXISTS (SELECT 1 FROM team_staged_clips t WHERE t.item_id = p.id)",
            params![item.to_string(), now_unix_ms() as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?;
        Ok(row.and_then(|(space, scope)| {
            let allowed = match scope {
                None | Some(0 | 2) => true,
                Some(1) => unisync_protocol::SharingScope::NonApple.allows(platform),
                _ => false,
            };
            SpaceId::from_u8(space).filter(|_| allowed)
        }))
    }

    /// Returns true if the item is visible OR was deleted within the Undo grace window.
    pub(crate) fn is_clipboard_item_retained_or_undoable(
        &self,
        item: Uuid,
        undo_cutoff_ms: u64,
    ) -> Result<bool, StorageError> {
        Ok(self.conn.lock().expect("db lock").query_row(
            "SELECT EXISTS(
                SELECT 1 FROM paste_items
                WHERE id = ?1
                  AND ((is_deleted = 0 AND local_only_deleted = 0)
                       OR COALESCE(deleted_at_ms, updated_phys_ms) >= ?2)
            )",
            params![item.to_string(), undo_cutoff_ms as i64],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn fits_download_budget(&self, bytes: u64, budget: u64) -> Result<bool, StorageError> {
        let Some(remaining) = budget.checked_sub(bytes) else { return Ok(false) };
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn.prepare(
            "SELECT cached_bytes FROM clipboard_downloads WHERE kept_offline = 0 AND cached_bytes > 0",
        )?;
        let mut available = remaining;
        for row in stmt.query_map([], |row| row.get::<_, i64>(0))? {
            let Some(left) = available.checked_sub(row? as u64) else { return Ok(false) };
            available = left;
        }
        Ok(true)
    }

    // Forget only paths created by the automatic worker. Copies saved by the
    // user elsewhere, including paths with a similar prefix, remain untouched.
    pub(crate) fn detach_evicted_cache(&self, item: Uuid, dir: &Path) -> Result<bool, StorageError> {
        let id = item.to_string();
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction()?;
        let evicted = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM clipboard_downloads
             WHERE item_id = ?1 AND kept_offline = 0 AND cached_bytes = 0 AND next_attempt_ms IS NULL)",
            [&id], |row| row.get::<_, bool>(0),
        )?;
        if evicted {
            let prefix = format!("{}{}", dir.display(), std::path::MAIN_SEPARATOR);
            tx.execute(
                "DELETE FROM component_sources WHERE item_id = ?1 AND substr(path, 1, length(?2)) = ?2",
                params![id, prefix],
            )?;
        }
        tx.commit()?;
        Ok(evicted)
    }

    pub(crate) fn has_cached_clipboard_download(&self, item: Uuid) -> Result<bool, StorageError> {
        Ok(self.conn.lock().expect("db lock").query_row(
            "SELECT EXISTS(SELECT 1 FROM clipboard_downloads WHERE item_id = ?1 AND cached_bytes > 0)",
            [item.to_string()], |row| row.get(0),
        )?)
    }

    pub(crate) fn has_clipboard_components_under(&self, item: Uuid, dir: &Path) -> Result<bool, StorageError> {
        let dir_canonical = normalize_path_key(dir);
        let dir_lexical = normalize_path_lexical(dir);
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn.prepare("SELECT path FROM component_sources WHERE item_id = ?1")?;
        let rows = stmt.query_map([item.to_string()], |row| row.get::<_, String>(0))?;
        for row in rows {
            let stored = row?;
            let stored_norm = normalize_path_lexical(Path::new(&stored));
            if stored_norm.starts_with(&dir_canonical) || stored_norm.starts_with(&dir_lexical) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Enqueues a durable background task (persisted in SQLite immediately).
    pub fn enqueue_task(&self, kind: &TaskKind, run_at_ms: u64) -> Result<i64, StorageError> {
        let mut payload = Vec::new();
        ciborium::into_writer(kind, &mut payload).map_err(|e| StorageError::Cbor(e.to_string()))?;
        let now = now_unix_ms() as i64;
        let conn = self.conn.lock().expect("db lock");
        conn.execute(
            "INSERT INTO durable_tasks (status, payload_cbor, attempts, next_run_at_ms, created_at_ms, updated_at_ms)
             VALUES ('PENDING', ?1, 0, ?2, ?3, ?3)",
            params![payload, run_at_ms as i64, now],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Claims up to `batch_size` due tasks atomically (`PENDING` -> `IN_PROGRESS`).
    pub fn claim_due_tasks(
        &self,
        now_ms: u64,
        batch_size: u32,
    ) -> Result<Vec<DurableTask>, StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction()?;
        let mut stmt = tx.prepare(
            "SELECT id, payload_cbor, attempts, next_run_at_ms FROM durable_tasks
             WHERE status = 'PENDING' AND next_run_at_ms <= ?1
             ORDER BY next_run_at_ms ASC, id ASC LIMIT ?2",
        )?;
        let rows: Vec<(i64, Vec<u8>, i64, i64)> = stmt
            .query_map(params![now_ms as i64, batch_size as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<Result<_, _>>()?;
        drop(stmt);

        let mut tasks = Vec::with_capacity(rows.len());
        for (id, payload, attempts, next_run) in rows {
            let kind: TaskKind = match ciborium::from_reader(payload.as_slice()) {
                Ok(kind) => kind,
                Err(e) => {
                    tracing::warn!(
                        task_id = id,
                        error = %e,
                        "quarantining corrupt durable_tasks row so queue cannot stall"
                    );
                    tx.execute("DELETE FROM durable_tasks WHERE id = ?1", params![id])?;
                    continue;
                }
            };
            tx.execute(
                "UPDATE durable_tasks SET status = 'IN_PROGRESS', attempts = attempts + 1, updated_at_ms = ?1 WHERE id = ?2",
                params![now_ms as i64, id],
            )?;
            tasks.push(DurableTask {
                id,
                kind,
                attempts: (attempts as u32) + 1,
                next_run_at_ms: next_run as u64,
            });
        }
        tx.commit()?;
        Ok(tasks)
    }

    pub fn complete_task(&self, task_id: i64) -> Result<(), StorageError> {
        let conn = self.conn.lock().expect("db lock");
        conn.execute("DELETE FROM durable_tasks WHERE id = ?1", params![task_id])?;
        Ok(())
    }

    pub fn retry_task(&self, task_id: i64, backoff_ms: u64) -> Result<(), StorageError> {
        let now = now_unix_ms();
        let next = now.saturating_add(backoff_ms) as i64;
        let conn = self.conn.lock().expect("db lock");
        conn.execute(
            "UPDATE durable_tasks SET status = 'PENDING', next_run_at_ms = ?1, updated_at_ms = ?2 WHERE id = ?3",
            params![next, now as i64, task_id],
        )?;
        Ok(())
    }

    /// Runs retention garbage collection:
    /// - Strips blobs & inline payloads from circle tombstones (`is_deleted = 1`) past the 120 s Undo grace window
    /// - Evicts locally-deleted (`local_only_deleted = 1`) rows past the 120 s Undo grace window (recording `replica_evictions`)
    /// - Expires untagged/unpinned media & file items last copied more than `media_ttl_ms` ago (default 7 days)
    /// - Evicts the least recently copied untagged/unpinned items when total untagged storage exceeds `max_storage_bytes` (default 2 GB)
    /// - Returns BLAKE3 hashes of blobs no longer referenced by any live row so `BlobStore` can delete them.
    pub fn run_gc(
        &self,
        now_ms: u64,
        media_ttl_ms: u64,
        max_storage_bytes: u64,
    ) -> Result<Vec<[u8; 32]>, StorageError> {
        Ok(self.run_gc_with_expirations(now_ms, media_ttl_ms, max_storage_bytes, None)?.orphaned)
    }

    pub(crate) fn set_media_capture_budget(&self, bytes: u64) {
        self.media_capture_budget.store(bytes, AtomicOrdering::Relaxed);
    }

    pub(crate) fn note_current_clipboard(&self, id: Uuid) {
        self.clipboard_usage.lock().expect("clipboard usage lock").note_current(id);
    }

    pub(crate) fn clipboard_image_capture(&self) -> ClipboardImageCapture {
        let clipboard = self.clipboard_usage.lock().expect("clipboard usage lock");
        ClipboardImageCapture { previous: clipboard.current, generation: clipboard.generation }
    }

    pub(crate) fn protect_clipboard_read(self: &Arc<Self>, target: ClipboardReadTarget) -> Arc<ClipboardRead> {
        let mut clipboard = self.clipboard_usage.lock().expect("clipboard usage lock");
        *clipboard.readers.entry(target).or_default() += 1;
        Arc::new(ClipboardRead { storage: Arc::clone(self), target })
    }

    fn ensure_media_capacity(
        &self,
        tx: &rusqlite::Transaction<'_>,
        owner: DeviceId,
        additional: u64,
        eviction: Option<(&ClipboardUsage, Option<Uuid>)>,
    ) -> Result<bool, StorageError> {
        let limit = self.media_capture_budget.load(AtomicOrdering::Relaxed);
        if limit == u64::MAX || additional == 0 {
            return Ok(true);
        }
        let stored: i64 = tx.query_row(
            "SELECT COALESCE(SUM(COALESCE(m.stored_bytes, CASE
                WHEN EXISTS (SELECT 1 FROM component_sources c WHERE c.item_id = p.id)
                OR EXISTS (SELECT 1 FROM paste_representations r WHERE r.item_id = p.id AND r.local_ref_path IS NOT NULL)
                THEN 0 ELSE p.total_size_bytes END)), 0)
             FROM paste_items p LEFT JOIN clipboard_media_size m ON m.item_id = p.id
             WHERE p.origin_device_id = ?1 AND p.primary_type IN (3, 4) AND p.total_size_bytes > 0
               AND p.is_deleted = 0 AND p.local_only_deleted = 0
             ",
            [owner.to_hex()], |row| row.get(0),
        )?;
        let mut excess = (stored as u64).saturating_add(additional).saturating_sub(limit);
        if excess == 0 {
            return Ok(true);
        }
        if let Some((clipboard, replacement)) = eviction.filter(|_| additional <= limit) {
            let reading_blobs = clipboard.readers.keys().any(|key| matches!(key, ClipboardReadTarget::Blob(_)));
            let mut blobs = reading_blobs.then(|| tx.prepare("SELECT blob_hash FROM item_blob_hashes WHERE item_id = ?1")).transpose()?;
            let current = clipboard.current.map(|id| id.to_string());
            let replacement = replacement.map(|id| id.to_string());
            let mut stmt = tx.prepare(
                "SELECT p.id, COALESCE(m.stored_bytes, CASE
                    WHEN EXISTS (SELECT 1 FROM component_sources c WHERE c.item_id = p.id)
                    OR EXISTS (SELECT 1 FROM paste_representations r WHERE r.item_id = p.id AND r.local_ref_path IS NOT NULL)
                    THEN 0 ELSE p.total_size_bytes END) AS stored
                 FROM paste_items p LEFT JOIN clipboard_media_size m ON m.item_id = p.id
                 WHERE p.origin_device_id = ?1 AND p.primary_type IN (3, 4)
                   AND p.is_deleted = 0 AND p.local_only_deleted = 0 AND p.is_pinned = 0
                   AND NOT EXISTS (SELECT 1 FROM item_tags t WHERE t.item_id = p.id)
                   AND NOT EXISTS (SELECT 1 FROM clipboard_downloads d WHERE d.item_id = p.id AND d.kept_offline = 1)
                   AND (?2 IS NULL OR p.id != ?2 OR (p.id = ?3 AND p.primary_type = ?4))
                   AND stored > 0
                 ORDER BY p.copied_phys_ms, p.copied_logical, p.id",
            )?;
            let mut rows = stmt.query(params![owner.to_hex(), current, replacement, PasteType::Image.as_u8()])?;
            let mut victims = Vec::new();
            while excess > 0 {
                let Some(row) = rows.next()? else { break };
                let id = row.get::<_, String>(0)?;
                let uuid = Uuid::parse_str(&id).map_err(|e| StorageError::Corrupt(e.to_string()))?;
                if clipboard.readers.contains_key(&ClipboardReadTarget::Item(uuid))
                    || clipboard.readers.contains_key(&ClipboardReadTarget::Sharing(uuid))
                {
                    continue;
                }
                if let Some(blobs) = blobs.as_mut() {
                    let mut hashes = blobs.query([&id])?;
                    let mut busy = false;
                    while let Some(entry) = hashes.next()? {
                        if clipboard.readers.contains_key(&ClipboardReadTarget::Blob(entry.get(0)?)) {
                            busy = true;
                            break;
                        }
                    }
                    if busy { continue; }
                }
                victims.push(id);
                excess = excess.saturating_sub(row.get::<_, i64>(1)?.max(0) as u64);
            }
            if excess == 0 {
                for id in victims {
                    tx.execute("DELETE FROM paste_fts WHERE item_id = ?1", [&id])?;
                    tx.execute("DELETE FROM paste_items WHERE id = ?1", [&id])?;
                }
                replication::prune_evicted_replicas(tx)?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) fn run_gc_with_expirations(
        &self,
        now_ms: u64,
        media_ttl_ms: u64,
        max_storage_bytes: u64,
        local_device: Option<DeviceId>,
    ) -> Result<GcOutcome, StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction()?;

        let media_cutoff = now_ms.saturating_sub(media_ttl_ms) as i64;
        let undo_cutoff = now_ms.saturating_sub(UNDO_GRACE_MS) as i64;
        let owner = local_device.map(|device| device.to_hex()).unwrap_or_default();

        // Collect candidate blob hashes before stripping tombstones or deleting rows
        let mut candidate_hashes: Vec<[u8; 32]> = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT DISTINCT r.blob_hash FROM item_blob_hashes r
                 JOIN paste_items p ON p.id = r.item_id
                 WHERE r.blob_hash IS NOT NULL
                   AND (
                       ((p.is_deleted = 1 OR p.local_only_deleted = 1)
                        AND COALESCE(p.deleted_at_ms, p.updated_phys_ms) < ?3)
                       OR (
                           p.is_deleted = 0 AND p.local_only_deleted = 0 AND p.is_pinned = 0
                           AND NOT EXISTS (
                               SELECT 1 FROM clipboard_downloads d WHERE d.item_id = p.id AND d.kept_offline = 1
                           )
                           AND ((p.is_otp != 0 AND p.received_bridge = 0 AND p.expires_at_ms <= ?2)
                                OR NOT EXISTS (SELECT 1 FROM item_tags t WHERE t.item_id = p.id))
                           AND (
                               (p.primary_type IN (3, 4) AND p.copied_phys_ms < ?1 AND p.origin_device_id != ?4)
                               OR (p.expires_at_ms IS NOT NULL AND p.expires_at_ms <= ?2)
                           )
                       )
                   )",
            )?;
            let rows = stmt.query_map(params![media_cutoff, now_ms as i64, undo_cutoff, &owner], |r| {
                r.get::<_, Vec<u8>>(0)
            })?;
            for row in rows {
                let b = row?;
                if b.len() == 32 {
                    let mut arr = [0u8; 32];
                    arr.copy_from_slice(&b);
                    candidate_hashes.push(arr);
                }
            }
        }

        // 1. Strip blob references & inline payloads from circle tombstones past Undo grace
        //    (keeps minimal tombstone metadata for causal peer catch-up without leaking blobs).
        let expired_tombstones: Vec<(String, Vec<u8>)> = {
            let mut stmt = tx.prepare(
                "SELECT p.id, p.record_cbor FROM paste_items p
                 WHERE p.is_deleted = 1
                   AND COALESCE(p.deleted_at_ms, p.updated_phys_ms) < ?1
                   AND (
                       p.total_size_bytes > 0
                       OR p.is_otp = 1
                       OR p.content_hash != zeroblob(32)
                       OR EXISTS (SELECT 1 FROM paste_representations r WHERE r.item_id = p.id)
                       OR EXISTS (SELECT 1 FROM manifest_hashes m WHERE m.item_id = p.id)
                       OR EXISTS (SELECT 1 FROM component_sources c WHERE c.item_id = p.id)
                       OR EXISTS (SELECT 1 FROM clipboard_downloads d WHERE d.item_id = p.id)
                       OR EXISTS (SELECT 1 FROM clipboard_descriptions d WHERE d.item_id = p.id)
                   )",
            )?;
            let rows = stmt.query_map(params![undo_cutoff], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for (id, raw) in expired_tombstones {
            let Ok(mut rec) = ciborium::from_reader::<PasteRecord, _>(raw.as_slice()) else {
                tracing::warn!("could not scrub one corrupt clipboard tombstone");
                continue;
            };
            tx.execute("DELETE FROM clipboard_descriptions WHERE item_id = ?1", params![&id])?;
            tx.execute("DELETE FROM paste_representations WHERE item_id = ?1", params![&id])?;
            tx.execute("DELETE FROM manifest_hashes WHERE item_id = ?1", params![&id])?;
            tx.execute("DELETE FROM component_sources WHERE item_id = ?1", params![&id])?;
            tx.execute("DELETE FROM clipboard_downloads WHERE item_id = ?1", params![&id])?;
            tx.execute("DELETE FROM paste_fts WHERE item_id = ?1", params![&id])?;
            replication::scrub_tombstone(&tx, &mut rec)?;
            write_paste_row(&tx, &rec, &[])?;
        }

        // 2. Evict local-only deleted items past the 120 s Undo grace window (even if synced, pinned,
        //    tagged, or kept offline — the user explicitly deleted them locally; `prune_evicted_replicas`
        //    records `replica_evictions` so peers never resurrect them).
        tx.execute(
            "DELETE FROM paste_fts WHERE item_id IN (
                SELECT id FROM paste_items
                WHERE is_deleted = 0 AND local_only_deleted = 1
                  AND COALESCE(deleted_at_ms, updated_phys_ms) < ?1
            )",
            params![undo_cutoff],
        )?;
        tx.execute(
            "DELETE FROM paste_items
             WHERE is_deleted = 0 AND local_only_deleted = 1
               AND COALESCE(deleted_at_ms, updated_phys_ms) < ?1",
            params![undo_cutoff],
        )?;

        // 3. Expire unpinned records. Tags protect ordinary clipboard history from
        //    retention, but a passive code still has its deliberate expiry.
        tx.execute(
            "DELETE FROM paste_fts WHERE item_id IN (
                SELECT p.id FROM paste_items p
                WHERE p.is_deleted = 0 AND p.local_only_deleted = 0 AND p.is_pinned = 0
                  AND NOT EXISTS (
                      SELECT 1 FROM clipboard_downloads d WHERE d.item_id = p.id AND d.kept_offline = 1
                  )
                  AND ((p.is_otp != 0 AND p.received_bridge = 0 AND p.expires_at_ms <= ?2)
                       OR NOT EXISTS (SELECT 1 FROM item_tags t WHERE t.item_id = p.id))
                  AND (
                      (p.primary_type IN (3, 4) AND p.copied_phys_ms < ?1 AND p.origin_device_id != ?3)
                      OR (p.expires_at_ms IS NOT NULL AND p.expires_at_ms <= ?2)
                  )
            )",
            params![media_cutoff, now_ms as i64, &owner],
        )?;
        // The periodic expiry sweep can race retention GC. Only the transaction
        // that actually removes the row reports its expiry after commit.
        let mut expired = Vec::new();
        {
            let mut delete = tx.prepare(
                "DELETE FROM paste_items
             WHERE is_pinned = 0 AND is_deleted = 0 AND local_only_deleted = 0
               AND NOT EXISTS (
                   SELECT 1 FROM clipboard_downloads d WHERE d.item_id = paste_items.id AND d.kept_offline = 1
               )
               AND ((is_otp != 0 AND received_bridge = 0 AND expires_at_ms <= ?2)
                    OR NOT EXISTS (SELECT 1 FROM item_tags t WHERE t.item_id = paste_items.id))
               AND (
                   (primary_type IN (3, 4) AND copied_phys_ms < ?1 AND origin_device_id != ?3)
                   OR (expires_at_ms IS NOT NULL AND expires_at_ms <= ?2)
               )
             RETURNING CASE WHEN expires_at_ms <= ?2 THEN id END, is_otp",
            )?;
            let mut rows = delete.query(params![media_cutoff, now_ms as i64, &owner])?;
            while let Some(row) = rows.next()? {
                if let Some(id) = row.get::<_, Option<String>>(0)? {
                    if let Ok(id) = Uuid::parse_str(&id) {
                        expired.push((id, row.get(1)?));
                    }
                }
            }
        }

        // Download rows represent remote metadata. Charge bytes only after they
        // are cached. Reclaim replaceable payloads before considering any history.
        let costs = {
            let mut stmt = tx.prepare(
                "SELECT p.id, d.item_id IS NOT NULL,
                        CASE WHEN m.stored_bytes IS NOT NULL THEN m.stored_bytes
                             WHEN d.item_id IS NOT NULL THEN d.cached_bytes
                             WHEN p.primary_type = ?1 AND p.total_size_bytes > ?2 AND (
                                 EXISTS (SELECT 1 FROM component_sources c WHERE c.item_id = p.id)
                                 OR EXISTS (SELECT 1 FROM paste_representations r WHERE r.item_id = p.id AND r.local_ref_path IS NOT NULL)
                             ) THEN 0
                             ELSE p.total_size_bytes END AS cost,
                        p.origin_device_id = ?3 AND p.primary_type IN (3, 4)
                 FROM paste_items p LEFT JOIN clipboard_downloads d ON d.item_id = p.id
                 LEFT JOIN clipboard_media_size m ON m.item_id = p.id
                 WHERE p.is_deleted = 0 AND p.is_pinned = 0 AND p.local_only_deleted = 0
                   AND COALESCE(d.kept_offline, 0) = 0
                   AND NOT EXISTS (SELECT 1 FROM item_tags t WHERE t.item_id = p.id)
                 ORDER BY d.item_id IS NULL, p.copied_phys_ms, p.copied_logical, p.id",
            )?;
            let rows = stmt.query_map(
                params![PasteType::File.as_u8(), unisync_protocol::DEFAULT_LOCAL_REF_THRESHOLD_BYTES as i64, &owner],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?, r.get::<_, i64>(2)?, r.get::<_, bool>(3)?)),
            )?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let mut total: u128 = costs.iter()
            .filter(|(_, _, _, protected)| !protected)
            .map(|(_, _, size, _)| (*size).max(0) as u128)
            .sum();
        let budget = max_storage_bytes as u128;
        let mut trimming_history = false;
        for (id, automatic, size, protected) in costs {
            if total <= if trimming_history { budget * 4 / 5 } else { budget } {
                break;
            }
            if size <= 0 || protected {
                continue;
            }
            total -= size as u128;
            let mut stmt = tx.prepare(
                "SELECT blob_hash FROM item_blob_hashes WHERE item_id = ?1 AND blob_hash IS NOT NULL",
            )?;
            for row in stmt.query_map([&id], |r| r.get::<_, Vec<u8>>(0))? {
                if let Ok(hash) = row?.try_into() {
                    candidate_hashes.push(hash);
                }
            }
            if automatic {
                tx.execute(
                    "UPDATE clipboard_downloads SET cached_bytes = 0, next_attempt_ms = NULL
                     WHERE item_id = ?1 AND kept_offline = 0",
                    [&id],
                )?;
            } else {
                trimming_history = true;
                tx.execute("DELETE FROM paste_fts WHERE item_id = ?1", [&id])?;
                tx.execute("DELETE FROM paste_items WHERE id = ?1", [&id])?;
            }
        }

        replication::prune_evicted_replicas(&tx)?;

        let mut orphaned = Vec::new();
        for hash in candidate_hashes {
            if !orphaned.contains(&hash) && !has_blob_owner(&tx, &hash, local_device)? {
                orphaned.push(hash);
            }
        }

        tx.commit()?;
        Ok(GcOutcome { orphaned, expired })
    }

    pub fn all_visible_items(&self) -> Result<Vec<PasteRecord>, StorageError> {
        self.search_items(&SearchFilter {
            limit: 500,
            ..Default::default()
        })
    }

    /// Returns ALL visible (non-deleted, non-expired) clipboard items without the 500-item UI page cap
    /// (used by full encrypted backup export).
    pub fn export_all_visible_items(&self) -> Result<Vec<PasteRecord>, StorageError> {
        Ok(self.backup_items()?.into_iter().map(|(record, _, _)| record).collect())
    }

    pub(crate) fn backup_items(&self) -> Result<Vec<(PasteRecord, SpaceId, SharingScope)>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let now = now_unix_ms() as i64;
        let mut stmt = conn.prepare(
            "SELECT p.record_cbor, p.space_id,
                 CASE WHEN p.received_bridge = 1 OR s.circle_id !=
                     COALESCE((SELECT circle_id FROM circle_state WHERE id = 1), '')
                     THEN 0 ELSE COALESCE(s.scope, 0) END
             FROM paste_items p LEFT JOIN replica_state s ON s.item_id = p.id
             WHERE p.is_deleted = 0 AND p.local_only_deleted = 0 AND p.received_bridge = 0
               AND (p.is_pinned = 1 OR p.expires_at_ms IS NULL OR p.expires_at_ms > ?1)
             ORDER BY p.is_pinned DESC, p.copied_phys_ms DESC, p.copied_logical DESC, p.id DESC",
        )?;
        let rows = stmt.query_map(params![now], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, u8>(1)?, r.get::<_, i64>(2)?)))?;
        let mut out = Vec::new();
        for row in rows {
            let (bytes, space, scope) = row?;
            let rec: PasteRecord = ciborium::from_reader(bytes.as_slice())
                .map_err(|e| StorageError::Cbor(e.to_string()))?;
            let space = SpaceId::from_u8(space).ok_or_else(|| StorageError::Replication("unknown backup Space".into()))?;
            let scope = match scope {
                1 => SharingScope::NonApple,
                2 => SharingScope::Circle,
                _ => SharingScope::Local,
            };
            out.push((rec, space, scope));
        }
        Ok(out)
    }

    pub(crate) fn restore_backup_rows(
        &self,
        records: &[BackupRestoreRow],
    ) -> Result<(usize, HashSet<Uuid>), StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut restored = 0;
        let mut out_of_space = HashSet::new();
        for BackupRestoreRow { source_id: source, record, space, scope, hashes, legacy } in records {
            let scope_value = replication::scope_value(*scope);
            let already_present: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM paste_items p
                 LEFT JOIN replica_state s ON s.item_id = p.id
                 WHERE p.content_hash = ?2 AND (?6 OR (p.space_id = ?3 AND COALESCE(s.scope, 0) = ?4
                   AND (?4 = 0 OR s.circle_id = COALESCE((SELECT circle_id FROM circle_state WHERE id = 1), ''))))
                   AND p.is_deleted = 0 AND p.local_only_deleted = 0 AND p.received_bridge = 0
                   AND (p.is_pinned = 1 OR p.expires_at_ms IS NULL OR p.expires_at_ms > ?5)
                   AND (p.id = ?1 OR EXISTS (SELECT 1 FROM backup_restore_sources b
                       WHERE b.restored_id = p.id AND b.source_id = ?1 AND b.content_hash = ?2
                         AND (?6 OR (b.space_id = ?3 AND b.scope = ?4)))))",
                params![source.to_string(), record.content_hash.as_slice(), space.as_u8(), scope_value, now_unix_ms() as i64, legacy],
                |row| row.get(0),
            )?;
            if already_present {
                continue;
            }
            if record.primary_type.is_media_or_file()
                && !self.ensure_media_capacity(&tx, record.origin_device_id, record.total_size_bytes, None)?
            {
                out_of_space.insert(*source);
                continue;
            }
            replication::save_state(&tx, &ReplicaState {
                scope: *scope,
                base: record.clone(),
                mutations: if *space == SpaceId::Work {
                    vec![PasteMutation::SetSpace { item_id: record.id, space_id: *space, hlc: record.updated_hlc }]
                } else {
                    Vec::new()
                },
            })?;
            write_paste_row_with_space(&tx, record, &[], Some((*space, false)))?;
            write_side_index(&tx, record.id, &PasteSideIndex {
                manifest_hashes: hashes,
                component_sources: &[],
                stored_media_bytes: record.primary_type.is_media_or_file().then_some(record.total_size_bytes),
                ..Default::default()
            })?;
            update_cursor(&tx, record.origin_device_id, record.updated_hlc)?;
            tx.execute("INSERT OR REPLACE INTO backup_restore_sources VALUES (?1, ?2, ?3, ?4, ?5)",
                params![source.to_string(), record.content_hash.as_slice(), space.as_u8(), scope_value, record.id.to_string()])?;
            restored += 1;
        }
        tx.commit()?;
        Ok((restored, out_of_space))
    }

    /// Returns all distinct tags currently assigned to visible (non-expired) clipboard items (alphabetically sorted).
    pub fn list_all_tags(&self) -> Result<Vec<String>, StorageError> {
        let conn = self.conn.lock().expect("db lock");
        let now = now_unix_ms() as i64;
        let mut stmt = conn.prepare(
            "SELECT DISTINCT t.tag FROM item_tags t
             JOIN paste_items p ON p.id = t.item_id
             WHERE p.is_deleted = 0 AND p.local_only_deleted = 0
               AND (p.expires_at_ms IS NULL OR p.expires_at_ms > ?1)
             ORDER BY t.tag ASC",
        )?;
        let rows = stmt.query_map(params![now], |r| r.get::<_, String>(0))?;
        let mut tags = Vec::new();
        for row in rows {
            tags.push(row?);
        }
        Ok(tags)
    }

    /// Restores a locally-only deleted item immediately (used for 60s Undo window).
    pub fn restore_local_only_deleted(&self, item_id: Uuid) -> Result<bool, StorageError> {
        self.restore_local_deletion(item_id, None, None)
    }

    pub(crate) fn restore_local_deletion(
        &self,
        item_id: Uuid,
        expected_ms: Option<i64>,
        space: Option<SpaceId>,
    ) -> Result<bool, StorageError> {
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn.transaction()?;
        let id_str = item_id.to_string();
        let raw: Option<Vec<u8>> = tx
            .query_row(
                "SELECT record_cbor FROM paste_items WHERE id = ?1 AND local_only_deleted = 1
                   AND (?2 IS NULL OR (deleted_at_ms = ?2 AND is_deleted = 0
                   AND (expires_at_ms IS NULL OR expires_at_ms > ?3)
                   AND (?4 IS NULL OR space_id = ?4)))",
                params![&id_str, expected_ms, now_unix_ms() as i64, space.map(|s| s.as_u8())],
                |r| r.get(0),
            )
            .optional()?;
        let Some(raw) = raw else {
            return Ok(false);
        };
        let rec: PasteRecord =
            ciborium::from_reader(raw.as_slice()).map_err(|e| StorageError::Cbor(e.to_string()))?;
        tx.execute(
            "UPDATE paste_items
             SET local_only_deleted = 0,
                 deleted_at_ms = CASE WHEN is_deleted = 1 THEN deleted_at_ms ELSE NULL END
             WHERE id = ?1",
            params![&id_str],
        )?;
        write_paste_row(&tx, &rec, &[])?;
        tx.commit()?;
        Ok(true)
    }
}

fn index_manifest(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    blob: &unisync_protocol::BlobRef,
) -> Result<(), StorageError> {
    let mut stmt = tx.prepare("INSERT OR IGNORE INTO manifest_hashes VALUES (?1, ?2)")?;
    for entry in blob.file_manifest.iter().filter(|e| !e.is_dir) {
        stmt.execute(params![id, entry.blake3.as_slice()])?;
    }
    Ok(())
}

use replication::replica_state;

pub(crate) type FileManifestSignature = Vec<(String, bool, u64, [u8; 32])>;

pub(crate) fn file_manifest_signature(rec: &PasteRecord) -> Option<FileManifestSignature> {
    let blob = rec
        .representations
        .iter()
        .find(|r| r.rep_type == PasteType::File)
        .and_then(|r| r.blob_ref.as_ref())?;
    if !blob.file_manifest.is_empty() {
        Some(
            blob.file_manifest
                .iter()
                .map(|e| (e.relative_path.clone(), e.is_dir, e.size_bytes, e.blake3))
                .collect(),
        )
    } else {
        let name = blob.file_name.clone().unwrap_or_default();
        Some(vec![(name, false, blob.total_size_bytes, blob.blob_hash)])
    }
}

pub(crate) fn file_records_equivalent(a: &PasteRecord, b: &PasteRecord) -> bool {
    a.primary_type == PasteType::File
        && b.primary_type == PasteType::File
        && a.content_hash == b.content_hash
        && file_manifest_signature(a) == file_manifest_signature(b)
}

pub(crate) fn normalize_path_lexical(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let raw = path.to_string_lossy();
        let stripped = if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{unc}")
        } else if let Some(local) = raw.strip_prefix(r"\\?\") {
            local.to_string()
        } else {
            raw.into_owned()
        };
        let norm = stripped.replace('/', "\\");
        PathBuf::from(norm.trim_end_matches('\\').to_lowercase())
    }
    #[cfg(not(windows))]
    {
        let mut out = PathBuf::new();
        for comp in path.components() {
            if !matches!(comp, std::path::Component::CurDir) {
                out.push(comp.as_os_str());
            }
        }
        out
    }
}

pub(crate) fn normalize_path_key(path: &Path) -> PathBuf {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    normalize_path_lexical(&resolved)
}

pub(crate) fn text_content_hash(
    plain: &[u8],
    rich: impl IntoIterator<Item = (PasteType, impl AsRef<[u8]>)>,
) -> [u8; 32] {
    let mut rich = rich.into_iter().peekable();
    if rich.peek().is_none() {
        return *blake3::hash(plain).as_bytes();
    }
    let mut hash = blake3::Hasher::new();
    hash.update(b"unisync-rich-text-v1");
    hash.update(&(plain.len() as u64).to_be_bytes());
    hash.update(plain);
    for (kind, bytes) in rich {
        let bytes = bytes.as_ref();
        hash.update(&[kind.as_u8()]);
        hash.update(&(bytes.len() as u64).to_be_bytes());
        hash.update(bytes);
    }
    *hash.finalize().as_bytes()
}

fn write_paste_row(
    tx: &rusqlite::Transaction<'_>,
    rec: &PasteRecord,
    local_ref_paths: &[(usize, PathBuf)],
) -> Result<(), StorageError> {
    write_paste_row_with_space(tx, rec, local_ref_paths, None)
}

fn has_blob_owner(conn: &Connection, hash: &[u8; 32], local_device: Option<DeviceId>) -> Result<bool, StorageError> {
    Ok(conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM item_blob_hashes h JOIN paste_items p ON p.id = h.item_id
            LEFT JOIN clipboard_downloads d ON d.item_id = p.id
            WHERE h.blob_hash = ?1 AND (
                p.origin_device_id = ?2 OR d.item_id IS NULL OR d.kept_offline = 1 OR d.cached_bytes > 0
                OR p.is_deleted = 1 OR p.local_only_deleted = 1 OR p.is_pinned = 1
                OR EXISTS (SELECT 1 FROM item_tags t WHERE t.item_id = p.id)
            )
        )",
        params![hash.as_slice(), local_device.map(|id| id.to_hex())],
        |row| row.get(0),
    )?)
}

fn clear_clipboard_expiry(rec: &mut PasteRecord) -> bool {
    let can_keep_tagged = rec.otp_info.as_ref()
        .is_none_or(|otp| otp.channel == unisync_protocol::OtpChannel::Clipboard);
    let has_uncertain_clipboard_code = rec.otp_info.as_ref().is_some_and(|otp| {
        otp.channel == unisync_protocol::OtpChannel::Clipboard
            && (otp.confidence < 85 || !rec.plain_text_preview()
                .is_some_and(|text| crate::otp::has_explicit_code_context(&text, &otp.code)))
    });
    let protect = rec.expires_at_ms.is_some()
        && (rec.is_pinned || (can_keep_tagged && !rec.tags.is_empty()) || has_uncertain_clipboard_code);
    if protect {
        let deadline = rec.expires_at_ms.take();
        if let Some(otp) = rec.otp_info.as_mut() {
            otp.badge_expires_at_ms = deadline;
        }
    }
    protect
}

fn migrate_clipboard_expiry(tx: &rusqlite::Transaction<'_>) -> Result<(), StorageError> {
    let mut query = tx.prepare("SELECT record_cbor FROM paste_items WHERE expires_at_ms IS NOT NULL AND received_bridge = 0")?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let Ok(mut record) = ciborium::from_reader::<PasteRecord, _>(row.get::<_, Vec<u8>>(0)?.as_slice()) else {
            tracing::warn!("could not migrate one clipboard expiry record");
            continue;
        };
        if clear_clipboard_expiry(&mut record) {
            let mut encoded = Vec::new();
            ciborium::into_writer(&record, &mut encoded).map_err(|e| StorageError::Cbor(e.to_string()))?;
            tx.execute("UPDATE paste_items SET expires_at_ms = NULL, record_cbor = ?2 WHERE id = ?1",
                params![record.id.to_string(), encoded])?;
            let state = match replica_state(tx, record.id) {
                Err(StorageError::Cbor(_)) => {
                    tracing::warn!("could not migrate one clipboard revision expiry");
                    None
                }
                result => result?,
            };
            if let Some(mut state) = state {
                if clear_clipboard_expiry(&mut state.base) {
                    replication::save_state(tx, &state)?;
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn write_paste_row_with_space(
    tx: &rusqlite::Transaction<'_>,
    rec: &PasteRecord,
    local_ref_paths: &[(usize, PathBuf)],
    space_override: Option<(SpaceId, bool)>,
) -> Result<(), StorageError> {
    let adjusted;
    let rec = if rec.expires_at_ms.is_some()
        && !space_override.is_some_and(|(_, bridged)| bridged)
        && !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM paste_items WHERE id = ?1 AND received_bridge = 1)",
            [rec.id.to_string()], |row| row.get::<_, bool>(0),
        )?
    {
        adjusted = {
            let mut record = rec.clone();
            clear_clipboard_expiry(&mut record);
            record
        };
        &adjusted
    } else {
        rec
    };
    let mut cbor = Vec::new();
    ciborium::into_writer(rec, &mut cbor).map_err(|e| StorageError::Cbor(e.to_string()))?;
    let id_str = rec.id.to_string();

    let deleted_at_ms: Option<i64> = rec.is_deleted.then(|| now_unix_ms() as i64);
    let is_otp: i64 = rec.otp_info.is_some() as i64;
    let otp_normalized_code: Option<&str> = rec
        .otp_info
        .as_ref()
        .map(|o| o.normalized_code.as_str());

    tx.execute(
        "INSERT INTO paste_items (
            id, origin_device_id,
            created_phys_ms, created_logical, created_node_id,
            updated_phys_ms, updated_logical, updated_node_id,
            primary_type, content_hash, source_app_id, source_app_name,
            is_code_snippet, is_pinned, is_deleted, local_only_deleted,
            deleted_at_ms, total_size_bytes, expires_at_ms, is_otp, otp_normalized_code, record_cbor, smart_lens,
            copy_override_phys_ms, copy_override_logical
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, 0, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24)
        ON CONFLICT(id) DO UPDATE SET
            origin_device_id = excluded.origin_device_id,
            created_phys_ms = excluded.created_phys_ms,
            created_logical = excluded.created_logical,
            created_node_id = excluded.created_node_id,
            primary_type = excluded.primary_type,
            source_app_id = excluded.source_app_id,
            source_app_name = excluded.source_app_name,
            is_code_snippet = excluded.is_code_snippet,
            updated_phys_ms = excluded.updated_phys_ms,
            updated_logical = excluded.updated_logical,
            updated_node_id = excluded.updated_node_id,
            copy_override_phys_ms = excluded.copy_override_phys_ms,
            copy_override_logical = excluded.copy_override_logical,
            content_hash = excluded.content_hash,
            is_pinned = excluded.is_pinned,
            is_deleted = excluded.is_deleted,
            deleted_at_ms = CASE
                WHEN excluded.is_deleted = 1 THEN COALESCE(paste_items.deleted_at_ms, excluded.deleted_at_ms)
                WHEN paste_items.local_only_deleted = 1 THEN paste_items.deleted_at_ms
                ELSE NULL
            END,
            total_size_bytes = excluded.total_size_bytes,
            expires_at_ms = excluded.expires_at_ms,
            is_otp = excluded.is_otp,
            otp_normalized_code = excluded.otp_normalized_code,
            smart_lens = excluded.smart_lens,
            record_cbor = excluded.record_cbor",
        params![
            id_str,
            rec.origin_device_id.to_hex(),
            rec.created_hlc.physical_ms as i64,
            rec.created_hlc.logical as i64,
            rec.created_hlc.node_id.to_hex(),
            rec.updated_hlc.physical_ms as i64,
            rec.updated_hlc.logical as i64,
            rec.updated_hlc.node_id.to_hex(),
            rec.primary_type.as_u8() as i64,
            rec.content_hash.as_slice(),
            rec.source_app_id.as_deref(),
            rec.source_app_name.as_deref(),
            rec.is_code_snippet as i64,
            rec.is_pinned as i64,
            rec.is_deleted as i64,
            deleted_at_ms,
            rec.total_size_bytes as i64,
            rec.expires_at_ms.map(|v| v as i64),
            is_otp,
            otp_normalized_code,
            cbor,
            crate::smart::classify_smart_lens(rec).as_str(),
            rec.copied_hlc.as_ref().map(|clock| clock.physical_ms as i64),
            rec.copied_hlc.as_ref().map(|clock| clock.logical),
        ],
    )?;

    if let Some((space_id, is_bridged)) = space_override {
        tx.execute(
            "UPDATE paste_items SET space_id = ?2, is_bridged = MAX(received_bridge, ?3) WHERE id = ?1",
            params![&id_str, space_id.as_u8() as i64, is_bridged as i64],
        )?;
    }

    if rec.primary_type == PasteType::File {
        if let Some(blob) = rec
            .representations
            .first()
            .and_then(|rep| rep.blob_ref.as_ref())
        {
            index_manifest(tx, &id_str, blob)?;
            for (index, path) in local_ref_paths {
                if let Some(entry) = blob.file_manifest.get(*index) {
                    tx.execute(
                        "INSERT OR IGNORE INTO component_sources VALUES (?1, ?2, ?3)",
                        params![&id_str, entry.blake3.as_slice(), path.to_string_lossy()],
                    )?;
                }
            }
        }
    }

    // Preserve existing local_ref_paths if not passed during a metadata-only update
    let existing_refs: Vec<(usize, String)> = {
        let mut stmt = tx.prepare(
            "SELECT rep_index, local_ref_path FROM paste_representations WHERE item_id = ?1 AND local_ref_path IS NOT NULL",
        )?;
        let rows = stmt
            .query_map(params![&id_str], |r| {
                Ok((r.get::<_, i64>(0)? as usize, r.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows
    };

    tx.execute(
        "DELETE FROM paste_representations WHERE item_id = ?1",
        params![&id_str],
    )?;
    for (idx, rep) in rec.representations.iter().enumerate() {
        let blob_hash: Option<&[u8]> = rep.blob_ref.as_ref().map(|b| b.blob_hash.as_slice());
        let ref_path: Option<String> = local_ref_paths
            .iter()
            .find(|(i, _)| {
                *i == idx
                    && rep
                        .blob_ref
                        .as_ref()
                        .is_none_or(|b| b.file_manifest.len() <= 1)
            })
            .map(|(_, p)| p.to_string_lossy().to_string())
            .or_else(|| {
                existing_refs
                    .iter()
                    .find(|(i, _)| *i == idx)
                    .map(|(_, s)| s.clone())
            });
        tx.execute(
            "INSERT INTO paste_representations (item_id, rep_index, rep_type, mime_type, blob_hash, local_ref_path, size_bytes)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                &id_str,
                idx as i64,
                rep.rep_type.as_u8() as i64,
                &rep.mime_type,
                blob_hash,
                ref_path,
                rep.size_bytes as i64
            ],
        )?;
    }

    // Update tags
    tx.execute("DELETE FROM item_tags WHERE item_id = ?1", params![&id_str])?;
    for tag in &rec.tags {
        let trimmed = tag.trim();
        if !trimmed.is_empty() {
            tx.execute(
                "INSERT OR IGNORE INTO item_tags (item_id, tag) VALUES (?1, ?2)",
                params![&id_str, trimmed],
            )?;
        }
    }

    // An ordinary integer key keeps FTS writes independent of the size of the index.
    tx.execute(
        "UPDATE paste_items SET smart_lens = ?2 WHERE id = ?1",
        params![&id_str, crate::smart::classify_smart_lens(rec).as_str()],
    )?;
    tx.execute(
        "DELETE FROM paste_fts WHERE rowid = (SELECT rowid FROM paste_fts_rows WHERE item_id = ?1) AND item_id = ?1",
        [&id_str],
    )?;
    let local_only_deleted: bool = tx
        .query_row(
            "SELECT local_only_deleted != 0 FROM paste_items WHERE id = ?1",
            params![&id_str],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(false);
    if !rec.is_deleted && !local_only_deleted {
        let mut search_parts = Vec::new();
        if let Some(preview) = rec.plain_text_preview() {
            search_parts.push(preview);
        }
        if let Some(ocr) = &rec.ocr_text {
            search_parts.push(ocr.clone());
        }
        if let Some(title) = &rec.url_title {
            search_parts.push(title.clone());
        }
        if let Some(otp) = &rec.otp_info {
            search_parts.push(otp.normalized_code.clone());
            if let Some(svc) = &otp.service_name {
                search_parts.push(svc.clone());
            }
            if let Some(dom) = &otp.domain_hint {
                search_parts.push(dom.clone());
            }
            if let Some(sender) = &otp.sender_label {
                search_parts.push(sender.clone());
            }
        }
        let tokenized = tokenize_for_fts(&search_parts.join(" "));
        let tags_text = tokenize_for_fts(&rec.tags.join(" "));
        let source_app = rec.source_app_name.as_deref().unwrap_or("");
        tx.execute(
            "DELETE FROM paste_fts_rows WHERE item_id = ?1 AND EXISTS (
                SELECT 1 FROM paste_fts WHERE rowid = paste_fts_rows.rowid AND item_id != ?1
             )",
            [&id_str],
        )?;
        tx.execute(
            "INSERT INTO paste_fts_rows (rowid, item_id)
             SELECT MAX(COALESCE((SELECT MAX(rowid) FROM paste_fts_rows), 0),
                        COALESCE((SELECT MAX(rowid) FROM paste_fts), 0)) + 1, ?1
             WHERE NOT EXISTS (SELECT 1 FROM paste_fts_rows WHERE item_id = ?1)",
            [&id_str],
        )?;
        tx.execute(
            "INSERT INTO paste_fts (rowid, item_id, search_text, tags_text, source_app)
             SELECT rowid, ?1, ?2, ?3, ?4 FROM paste_fts_rows WHERE item_id = ?1",
            params![&id_str, tokenized, tags_text, source_app],
        )?;
    }

    Ok(())
}

fn update_cursor(
    tx: &rusqlite::Transaction<'_>,
    origin: DeviceId,
    hlc: HlcTimestamp,
) -> Result<(), StorageError> {
    let origin_hex = origin.to_hex();
    let existing: Option<(i64, i64, String)> = tx
        .query_row(
            "SELECT max_phys_ms, max_logical, max_node_id FROM peer_cursors WHERE origin_device_id = ?1",
            params![&origin_hex],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;

    let should_update = match existing {
        None => true,
        Some((phys, log, node_hex)) => {
            let cur_node = DeviceId::from_hex(&node_hex).unwrap_or(origin);
            hlc > HlcTimestamp::new(phys as u64, log as u32, cur_node)
        }
    };

    if should_update {
        tx.execute(
            "INSERT INTO peer_cursors (origin_device_id, max_phys_ms, max_logical, max_node_id)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(origin_device_id) DO UPDATE SET
                max_phys_ms = excluded.max_phys_ms,
                max_logical = excluded.max_logical,
                max_node_id = excluded.max_node_id",
            params![
                origin_hex,
                hlc.physical_ms as i64,
                hlc.logical as i64,
                hlc.node_id.to_hex()
            ],
        )?;
    }
    Ok(())
}

/// Inserts spaces around CJK ideographs so SQLite FTS5 prefix search matches Chinese/Japanese/Korean seamlessly.
fn tokenize_for_fts(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if is_cjk(ch) {
            out.push(' ');
            out.push(ch);
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x3040..=0x30FF | 0xAC00..=0xD7AF
    )
}

fn build_fts_prefix_query(raw: &str) -> String {
    if !raw.chars().any(char::is_alphanumeric) {
        return String::new();
    }
    let tokenized = tokenize_for_fts(raw);
    let normalized: String = tokenized
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' || is_cjk(c) {
                c
            } else {
                ' '
            }
        })
        .collect();
    let terms: Vec<String> = normalized
        .split_whitespace()
        .take(32)
        .map(|t| format!("\"{t}\"*"))
        .collect();
    terms.join(" AND ")
}

pub(crate) fn tokenize_fts_text(text: &str) -> String {
    tokenize_for_fts(text)
}

pub(crate) fn fts_prefix_query(raw: &str) -> String {
    build_fts_prefix_query(raw)
}

pub(crate) fn platform_as_u8(platform: PlatformKind) -> u8 {
    platform as u8
}

pub(crate) fn platform_from_u8(v: u8) -> Option<PlatformKind> {
    match v {
        0 => Some(PlatformKind::MacOs),
        1 => Some(PlatformKind::Windows),
        2 => Some(PlatformKind::Linux),
        3 => Some(PlatformKind::Android),
        4 => Some(PlatformKind::Ios),
        5 => Some(PlatformKind::Browser),
        6 => Some(PlatformKind::Headless),
        _ => None,
    }
}

pub(crate) struct RawStoragePage {
    pub items: Vec<PasteRecord>,
    pub skipped_promoted_otp: bool,
    pub total_count: Option<usize>,
    pub has_fts: bool,
}

pub(crate) fn filter_allows_cd14_otp_promotion(filter: &ShelfSearchFilter, has_fts: bool) -> bool {
    !filter.pinned_only
        && !filter.active_otp_only
        && filter.smart_lens.is_none()
        && !has_fts
        && filter.tag.as_deref().is_none_or(|t| t.trim().is_empty())
        && (filter.paste_type.is_none() || filter.paste_type == Some(PasteType::Text))
        && (filter.clip_kind.is_none() || filter.clip_kind == Some(ClipKindFilter::Text))
}

fn query_top_active_otp_in_conn(
    conn: &Connection,
    now_ms: i64,
    space_id: Option<SpaceId>,
    origin_device_id: Option<DeviceId>,
) -> Result<Option<PasteRecord>, StorageError> {
    let mut otp_sql = String::from(
        "SELECT record_cbor FROM paste_items INDEXED BY idx_paste_otp_chrono
         WHERE is_deleted = 0 AND local_only_deleted = 0
           AND is_otp = 1
           AND (expires_at_ms IS NULL OR expires_at_ms > :now_ms)",
    );
    let mut otp_bindings: Vec<(&str, rusqlite::types::Value)> = vec![(":now_ms", now_ms.into())];
    if let Some(space) = space_id {
        otp_sql.push_str(" AND space_id = :space_id");
        otp_bindings.push((":space_id", (space.as_u8() as i64).into()));
    }
    if let Some(dev) = origin_device_id {
        otp_sql.push_str(" AND origin_device_id = :origin_dev");
        otp_bindings.push((":origin_dev", dev.to_hex().into()));
    }
    otp_sql.push_str(" ORDER BY copied_phys_ms DESC, copied_logical DESC, id DESC LIMIT 1");
    let otp_refs: Vec<(&str, &dyn rusqlite::ToSql)> = otp_bindings
        .iter()
        .map(|(k, v)| (*k, v as &dyn rusqlite::ToSql))
        .collect();
    let top_otp_raw: Option<Vec<u8>> = conn
        .query_row(&otp_sql, otp_refs.as_slice(), |r| r.get(0))
        .optional()?;
    match top_otp_raw {
        Some(bytes) => {
            let rec: PasteRecord = ciborium::from_reader(bytes.as_slice())
                .map_err(|e| StorageError::Cbor(e.to_string()))?;
            Ok(Some(rec))
        }
        None => Ok(None),
    }
}

/// Finalizes a canonical-order page candidate list (`fetched`, length up to `limit + 1`) into a
/// [`HistoryPage`] with exact `has_more`, deterministic `next_cursor`, and CD-14 OTP Slot-1 parity.
#[allow(clippy::too_many_arguments)]
pub(crate) fn finalize_history_page(
    mut fetched: Vec<PasteRecord>,
    limit: usize,
    sort_order: SortOrder,
    cursor: Option<&HistoryCursor>,
    skipped_promoted_otp: bool,
    extra_otp: Option<PasteRecord>,
    now_u64: u64,
    total_count: Option<usize>,
) -> HistoryPage {
    let mut has_more = fetched.len() > limit;
    if has_more {
        fetched.truncate(limit);
    }

    let carry_promoted = if skipped_promoted_otp {
        None
    } else {
        cursor.and_then(|c| c.promoted_otp_id)
    };

    let is_active_otp = |r: &PasteRecord| {
        r.otp_info.is_some() && r.expires_at_ms.is_none_or(|exp| exp > now_u64)
    };

    if sort_order == SortOrder::ChronologicalOnly && cursor.is_none() && !fetched.is_empty() {
        let has_otp_in_page = fetched.iter().any(is_active_otp);
        if !has_otp_in_page {
            if let Some(otp) = extra_otp.filter(|rec| {
                is_active_otp(rec) && !fetched.iter().any(|existing| existing.id == rec.id)
            }) {
                let promoted_id = otp.id;
                fetched.insert(0, otp);
                if fetched.len() > limit {
                    fetched.truncate(limit);
                    has_more = true;
                }
                let next_cursor = if has_more {
                    if fetched.len() >= 2 {
                        fetched.last().map(|r| {
                            HistoryCursor::from_record(r, sort_order, Some(promoted_id))
                        })
                    } else {
                        Some(HistoryCursor::top_excluding_otp(promoted_id))
                    }
                } else {
                    None
                };
                return HistoryPage {
                    items: fetched,
                    next_cursor,
                    has_more,
                    total_count,
                };
            }
        } else {
            // Capture the oldest chronological record in the page BEFORE moving active OTPs to
            // index 0 so the next page resumes immediately after the true chronological tail
            // without duplicating promoted OTPs.
            let tail_before_reorder = fetched.last().cloned();
            let mut otps = Vec::new();
            let mut rest = Vec::with_capacity(fetched.len());
            for rec in fetched {
                if is_active_otp(&rec) {
                    otps.push(rec);
                } else {
                    rest.push(rec);
                }
            }
            otps.extend(rest);
            let next_cursor = if has_more {
                tail_before_reorder
                    .as_ref()
                    .map(|r| HistoryCursor::from_record(r, sort_order, None))
            } else {
                None
            };
            return HistoryPage {
                items: otps,
                next_cursor,
                has_more,
                total_count,
            };
        }
    }

    let next_cursor = if has_more {
        fetched
            .last()
            .map(|r| HistoryCursor::from_record(r, sort_order, carry_promoted))
    } else {
        None
    };

    HistoryPage {
        items: fetched,
        next_cursor,
        has_more,
        total_count,
    }
}

type SearchSqlPlan = (
    String,
    Vec<(&'static str, rusqlite::types::Value)>,
    Option<SmartLens>,
    usize,
    usize,
    bool,
);

struct SearchBaseClause {
    joins: String,
    conditions: Vec<String>,
    bindings: Vec<(&'static str, rusqlite::types::Value)>,
    post_filter_lens: Option<SmartLens>,
    has_fts: bool,
}

struct SearchPageSqlPlan {
    sql: String,
    bindings: Vec<(&'static str, rusqlite::types::Value)>,
    post_filter_lens: Option<SmartLens>,
    has_fts: bool,
}

fn build_search_base_clause(filter: &ShelfSearchFilter, now_ms: i64) -> SearchBaseClause {
    let fts_query = filter
        .query
        .as_deref()
        .map(build_fts_prefix_query)
        .filter(|q| !q.is_empty());
    let literal_query = filter.query.as_deref().map(str::trim).filter(|q| !q.is_empty() && fts_query.is_none());
    let has_fts = fts_query.is_some() || literal_query.is_some();
    let tag_filter = filter
        .tag
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let mut joins = String::new();
    let mut conditions = vec![
        "p.is_deleted = 0".to_string(),
        "p.local_only_deleted = 0".to_string(),
        "(p.expires_at_ms IS NULL OR p.expires_at_ms > :now_ms)".to_string(),
    ];
    let mut bindings: Vec<(&'static str, rusqlite::types::Value)> = vec![(":now_ms", now_ms.into())];

    if let Some(q) = fts_query {
        joins.push_str("JOIN paste_fts f ON f.item_id = p.id ");
        conditions.push("paste_fts MATCH :fts".to_string());
        bindings.push((":fts", q.into()));
    } else if let Some(literal) = literal_query {
        joins.push_str("JOIN paste_fts_rows m ON m.item_id = p.id JOIN paste_fts f ON f.rowid = m.rowid ");
        conditions.push("instr(f.search_text, :literal) > 0".to_string());
        bindings.push((":literal", literal.to_owned().into()));
    }
    if let Some(tag) = tag_filter {
        joins.push_str("JOIN item_tags t ON t.item_id = p.id ");
        conditions.push("t.tag = :tag".to_string());
        bindings.push((":tag", tag.into()));
    }
    if let Some(space) = filter.space_id {
        conditions.push("p.space_id = :space_id".to_string());
        bindings.push((":space_id", (space.as_u8() as i64).into()));
    }
    if let Some(dev) = filter.origin_device_id {
        conditions.push("p.origin_device_id = :origin_dev".to_string());
        bindings.push((":origin_dev", dev.to_hex().into()));
    }
    if let Some(kind) = filter.clip_kind {
        match kind {
            ClipKindFilter::Text => {
                conditions.push("p.primary_type = 0".to_string());
                conditions.push("p.is_code_snippet = 0".to_string());
            }
            ClipKindFilter::Code => {
                conditions.push("p.primary_type = 0".to_string());
                conditions.push("p.is_code_snippet = 1".to_string());
            }
            ClipKindFilter::Rich => {
                conditions.push("p.primary_type IN (2, 5)".to_string());
            }
            ClipKindFilter::Url => conditions.push("p.primary_type = 1".to_string()),
            ClipKindFilter::Image => conditions.push("p.primary_type = 4".to_string()),
            ClipKindFilter::File => conditions.push("p.primary_type = 3".to_string()),
            ClipKindFilter::Color => conditions.push("p.primary_type = 6".to_string()),
        }
    }
    if let Some(pt) = filter.paste_type {
        conditions.push("p.primary_type = :ptype".to_string());
        bindings.push((":ptype", (pt.as_u8() as i64).into()));
    }
    if filter.pinned_only {
        conditions.push("p.is_pinned = 1".to_string());
    }
    if filter.active_otp_only || filter.smart_lens == Some(SmartLens::Codes) {
        conditions.push("p.is_otp = 1".to_string());
        // Without statistics SQLite prefers the history sort index even when no codes exist.
        if joins.is_empty() {
            joins.push_str(match filter.sort_order {
                SortOrder::PinnedFirst => "INDEXED BY idx_paste_otp_pinned ",
                SortOrder::ChronologicalOnly => "INDEXED BY idx_paste_otp_chrono ",
            });
        }
    }

    let post_filter_lens = match filter.smart_lens {
        Some(SmartLens::Codes) | None => None,
        Some(SmartLens::Media) => {
            conditions.push("p.is_otp = 0".to_string());
            conditions.push("p.primary_type = 4".to_string());
            None
        }
        Some(SmartLens::Files) => {
            conditions.push("p.is_otp = 0".to_string());
            conditions.push("p.primary_type = 3".to_string());
            None
        }
        Some(lens @ (SmartLens::Notes | SmartLens::WebContacts | SmartLens::DevDesign)) => {
            conditions.push("(p.smart_lens = :lens OR (p.smart_lens IS NULL AND clipboard_lens(p.record_cbor) = :lens))".to_string());
            bindings.push((":lens", lens.as_str().to_owned().into()));
            None
        }
    };

    SearchBaseClause {
        joins,
        conditions,
        bindings,
        post_filter_lens,
        has_fts,
    }
}

fn append_sort_order_sql(sql: &mut String, sort_order: SortOrder) {
    match sort_order {
        SortOrder::PinnedFirst => {
            sql.push_str(
                " ORDER BY p.is_pinned DESC, p.copied_phys_ms DESC, p.copied_logical DESC, p.id DESC",
            );
        }
        SortOrder::ChronologicalOnly => {
            sql.push_str(" ORDER BY p.copied_phys_ms DESC, p.copied_logical DESC, p.id DESC");
        }
    }
}

fn build_search_sql_and_bindings(filter: &ShelfSearchFilter, now_ms: i64) -> SearchSqlPlan {
    let limit = if filter.limit == 0 {
        50
    } else {
        filter.limit.min(500)
    } as usize;
    let offset = filter.offset as usize;
    let base = build_search_base_clause(filter, now_ms);

    let mut sql = format!("SELECT p.record_cbor FROM paste_items p {}", base.joins);
    sql.push_str("WHERE ");
    sql.push_str(&base.conditions.join(" AND "));
    append_sort_order_sql(&mut sql, filter.sort_order);

    let mut bindings = base.bindings;
    if base.post_filter_lens.is_none() {
        sql.push_str(" LIMIT :limit OFFSET :offset");
        bindings.push((":limit", (limit as i64).into()));
        bindings.push((":offset", (offset as i64).into()));
    }

    (sql, bindings, base.post_filter_lens, limit, offset, base.has_fts)
}

fn build_search_page_sql_and_bindings(
    filter: &ShelfSearchFilter,
    cursor: Option<&HistoryCursor>,
    sql_limit: usize,
    now_ms: i64,
) -> SearchPageSqlPlan {
    let mut base = build_search_base_clause(filter, now_ms);
    if let Some(c) = cursor {
        match filter.sort_order {
            SortOrder::PinnedFirst => {
                base.conditions.push(
                    "(p.is_pinned, p.copied_phys_ms, p.copied_logical, p.id) < (:c_pinned, :c_phys, :c_log, :c_id)"
                        .to_string(),
                );
                base.bindings
                    .push((":c_pinned", i64::from(c.is_pinned).into()));
                base.bindings
                    .push((":c_phys", (c.copied_phys_ms as i64).into()));
                base.bindings
                    .push((":c_log", (c.copied_logical as i64).into()));
                base.bindings.push((":c_id", c.id.to_string().into()));
            }
            SortOrder::ChronologicalOnly => {
                base.conditions.push(
                    "(p.copied_phys_ms, p.copied_logical, p.id) < (:c_phys, :c_log, :c_id)"
                        .to_string(),
                );
                base.bindings
                    .push((":c_phys", (c.copied_phys_ms as i64).into()));
                base.bindings
                    .push((":c_log", (c.copied_logical as i64).into()));
                base.bindings.push((":c_id", c.id.to_string().into()));
            }
        }
    }

    let mut sql = format!("SELECT p.record_cbor FROM paste_items p {}", base.joins);
    sql.push_str("WHERE ");
    sql.push_str(&base.conditions.join(" AND "));
    append_sort_order_sql(&mut sql, filter.sort_order);

    if base.post_filter_lens.is_none() {
        sql.push_str(" LIMIT :limit");
        base.bindings.push((":limit", (sql_limit as i64).into()));
    }

    SearchPageSqlPlan {
        sql,
        bindings: base.bindings,
        post_filter_lens: base.post_filter_lens,
        has_fts: base.has_fts,
    }
}

fn build_search_count_sql_and_bindings(
    filter: &ShelfSearchFilter,
    now_ms: i64,
) -> (String, Vec<(&'static str, rusqlite::types::Value)>) {
    let base = build_search_base_clause(filter, now_ms);
    let mut sql = format!("SELECT COUNT(*) FROM paste_items p {}", base.joins);
    sql.push_str("WHERE ");
    sql.push_str(&base.conditions.join(" AND "));
    (sql, base.bindings)
}

fn backfill_device_directory_tx(
    tx: &rusqlite::Transaction<'_>,
    snapshot: &CircleSnapshot,
) -> Result<usize, StorageError> {
    let mut map: HashMap<DeviceId, DeviceDirectoryEntry> = HashMap::new();
    let record_profile = |map: &mut HashMap<DeviceId, DeviceDirectoryEntry>,
                          prof: &DeviceProfile,
                          ts: u64,
                          clear_revoked: bool| {
        map.entry(prof.device_id)
            .and_modify(|e| {
                if !prof.device_name.trim().is_empty() {
                    e.last_known_name = prof.device_name.clone();
                }
                e.platform = prof.platform;
                if clear_revoked {
                    e.is_revoked = false;
                    e.revoked_at_ms = None;
                }
                e.last_seen_ms = Some(e.last_seen_ms.map_or(ts, |prev| prev.max(ts)));
            })
            .or_insert_with(|| DeviceDirectoryEntry {
                device_id: prof.device_id,
                last_known_name: prof.device_name.clone(),
                platform: prof.platform,
                is_revoked: false,
                revoked_at_ms: None,
                last_seen_ms: Some(ts),
            });
    };

    let mut epochs: Vec<&unisync_protocol::CircleEpoch> = snapshot.epoch_chain.iter().collect();
    if epochs
        .last()
        .is_none_or(|e| e.body.epoch < snapshot.latest_epoch.body.epoch)
    {
        epochs.push(&snapshot.latest_epoch);
    }

    for epoch in epochs {
        let ts = epoch.body.timestamp_ms;
        match &epoch.body.action {
            CircleAction::Create { founder } => {
                record_profile(&mut map, founder, ts, true);
            }
            CircleAction::AddMember { member } => {
                record_profile(&mut map, member, ts, true);
            }
            CircleAction::UpdateProfile { profile } => {
                record_profile(&mut map, profile, ts, false);
            }
            CircleAction::RevokeMember {
                revoked_device_id, ..
            } => {
                if let Some(entry) = map.get_mut(revoked_device_id) {
                    entry.is_revoked = true;
                    entry.revoked_at_ms = Some(ts);
                }
            }
        }
        for member in &epoch.body.members {
            record_profile(&mut map, member, ts, true);
        }
        for revoked_id in &epoch.body.revoked_ids {
            if let Some(entry) = map.get_mut(revoked_id) {
                entry.is_revoked = true;
                if entry.revoked_at_ms.is_none() {
                    entry.revoked_at_ms = Some(ts);
                }
            }
        }
    }

    let mut written = 0usize;
    let mut stmt = tx.prepare(
        "INSERT INTO device_directory_cache (
            device_id, last_known_name, platform, is_revoked, revoked_at_ms, last_seen_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(device_id) DO UPDATE SET
            last_known_name = excluded.last_known_name,
            platform = excluded.platform,
            is_revoked = excluded.is_revoked,
            revoked_at_ms = CASE
                WHEN excluded.is_revoked = 1 THEN COALESCE(excluded.revoked_at_ms, device_directory_cache.revoked_at_ms)
                ELSE NULL
            END,
            last_seen_ms = MAX(
                COALESCE(device_directory_cache.last_seen_ms, 0),
                COALESCE(excluded.last_seen_ms, 0)
            )",
    )?;
    for entry in map.values() {
        stmt.execute(params![
            entry.device_id.to_hex(),
            &entry.last_known_name,
            platform_as_u8(entry.platform) as i64,
            entry.is_revoked as i64,
            entry.revoked_at_ms.map(|v| v as i64),
            entry.last_seen_ms.map(|v| v as i64),
        ])?;
        written += 1;
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use unisync_protocol::{BlobRef, DeviceProfile, PasteRepresentation, PlatformKind};

    fn make_text_record(dev: DeviceId, text: &str, phys_ms: u64, logical: u32) -> PasteRecord {
        let bytes = text.as_bytes().to_vec();
        PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: dev,
            created_hlc: HlcTimestamp::new(phys_ms, logical, dev),
            updated_hlc: HlcTimestamp::new(phys_ms, logical, dev),
            copied_hlc: None,
            primary_type: PasteType::Text,
            content_hash: *blake3::hash(&bytes).as_bytes(),
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Text,
                mime_type: "text/plain".into(),
                inline_data: Some(bytes.clone()),
                blob_ref: None,
                size_bytes: bytes.len() as u64,
            }],
            source_app_id: None,
            source_app_name: Some("VS Code".into()),
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: vec![],
            ocr_text: None,
            url_title: None,
            total_size_bytes: bytes.len() as u64,
            expires_at_ms: None,
            relay_seen: vec![dev],
            otp_info: None,
        }
    }

    fn replication_circle(storage: &Storage) -> unisync_protocol::CircleId {
        let circle = unisync_protocol::CircleId([8; 16]);
        storage.conn.lock().unwrap().execute(
            "INSERT INTO circle_state VALUES (1, ?1, 1, x'00')",
            [circle.to_hex()],
        ).unwrap();
        circle
    }

    #[test]
    fn remote_large_file_metadata_does_not_count_as_cached_bytes() {
        let dir = tempdir().unwrap();
        let storage = Storage::open(dir.path().join("history.db"), &[1; 32]).unwrap();
        replication_circle(&storage);
        let origin = DeviceId([2; 16]);
        let now = now_unix_ms();
        let size = 10 * 1024 * 1024 * 1024;
        let mut record = make_text_record(origin, "video", now, 0);
        record.primary_type = PasteType::File;
        record.total_size_bytes = size;
        record.representations = vec![PasteRepresentation {
            rep_type: PasteType::File,
            mime_type: "video/mp4".into(),
            inline_data: None,
            size_bytes: size,
            blob_ref: Some(BlobRef {
                blob_hash: record.content_hash,
                total_size_bytes: size,
                file_name: Some("video.mp4".into()),
                image_width: None,
                image_height: None,
                thumbnail_bytes: None,
                file_manifest: vec![],
            }),
        }];
        storage.accept_replica(&ReplicaState {
            scope: SharingScope::Circle,
            base: record.clone(),
            mutations: vec![],
        }, Some(origin)).unwrap();
        let budget = 2 * 1024 * 1024 * 1024;
        storage.run_gc(now, 10_000, budget).unwrap();
        assert!(storage.get_item(record.id).unwrap().is_some());
        let older = make_text_record(origin, "preserve this history", now - 1, 0);
        storage.insert_or_merge_paste(&older, &[], true).unwrap();
        assert!(!storage.fits_download_budget(size, budget).unwrap());
        storage.finish_clipboard_download(record.id, false, size).unwrap();
        storage.run_gc(now, 10_000, budget).unwrap();
        assert!(storage.get_item(record.id).unwrap().is_some());
        assert!(storage.get_item(older.id).unwrap().is_some());
        assert!(!storage.has_cached_clipboard_download(record.id).unwrap());
        assert!(storage.fits_download_budget(budget, budget).unwrap());
        storage.finish_clipboard_download(record.id, false, budget - 1).unwrap();
        assert!(storage.fits_download_budget(1, budget).unwrap());
        assert!(!storage.fits_download_budget(2, budget).unwrap());
        storage.finish_clipboard_download(record.id, true, size).unwrap();
        storage.run_gc(now, 10_000, budget).unwrap();
        assert!(storage.is_clipboard_download_kept(record.id).unwrap());
        assert!(storage.has_cached_clipboard_download(record.id).unwrap());
        assert!(storage.get_item(older.id).unwrap().is_some());
    }

    #[test]
    fn demoted_download_metadata_does_not_own_cached_bytes() {
        let storage = Storage::open_in_memory(&[1; 32]).unwrap();
        let origin = DeviceId([1; 16]);
        let local = DeviceId([2; 16]);
        let item = make_file_record(origin, "automatic.bin", b"payload", false, 10, 0, None);
        let hash = item.representations[0].blob_ref.as_ref().unwrap().blob_hash;
        storage.insert_or_merge_paste(&item, &[], true).unwrap();
        storage.finish_clipboard_download(item.id, false, 7).unwrap();
        assert_eq!(storage.with_unreferenced_blob(&hash, Some(local), || ()).unwrap(), None);
        let outcome = storage.run_gc_with_expirations(30, u64::MAX, 0, Some(local)).unwrap();
        assert!(outcome.orphaned.contains(&hash));
        assert!(storage.get_item(item.id).unwrap().is_some());
        assert_eq!(storage.with_unreferenced_blob(&hash, Some(local), || ()).unwrap(), Some(()));
        storage.finish_clipboard_download(item.id, true, 7).unwrap();
        assert_eq!(storage.with_unreferenced_blob(&hash, Some(local), || ()).unwrap(), None);
    }

    #[test]
    fn migrated_profile_rebases_only_its_clipboard_paths() {
        let dir = tempdir().unwrap();
        let legacy = dir.path().join("legacy");
        let shared = dir.path().join("shared");
        std::fs::create_dir(&legacy).unwrap();
        std::fs::create_dir(&shared).unwrap();
        let storage = Storage::open(shared.join("history.db"), &[1; 32]).unwrap();
        let record = make_text_record(DeviceId([2; 16]), "fixture", now_unix_ms(), 0);
        storage.insert_or_merge_paste(&record, &[], false).unwrap();
        let attachment = Path::new("clipboard-imports").join("image.png");
        let path = legacy.join(&attachment);
        let external = dir.path().join("original.png");
        storage.remember_components(record.id, &[
            (record.content_hash, path),
            (record.content_hash, external.clone()),
        ]).unwrap();
        assert_eq!(storage.rebase_clipboard_profile_paths(&legacy, &shared).unwrap(), 1);
        let paths = storage.local_ref_paths(&record.content_hash).unwrap();
        assert_eq!(paths.len(), 2);
        assert!(paths.contains(&shared.canonicalize().unwrap().join(&attachment)));
        assert!(paths.contains(&external));
        assert_eq!(storage.rebase_clipboard_profile_paths(&legacy, &shared).unwrap(), 0);
    }

    #[test]
    fn lost_receipt_delete_repair_preserves_undo_and_never_sends_the_payload() {
        use unisync_protocol::{ReplicaDeleteNotice, SpaceId, WireMessage, SPACE_MASK_DUAL};
        let sender = Storage::open_in_memory(&[1; 32]).unwrap();
        let receiver = Storage::open_in_memory(&[2; 32]).unwrap();
        let unseen = Storage::open_in_memory(&[3; 32]).unwrap();
        let circle = replication_circle(&sender);
        replication_circle(&receiver);
        replication_circle(&unseen);
        let origin = DeviceId([1; 16]);
        let peer = DeviceId([2; 16]);
        let mut record = make_text_record(origin, "private undo payload", 500, 0);
        record.tags = vec!["sensitive label".into()];
        let now = now_unix_ms() as i64;
        sender.insert_paste_with_offers(&record, &[], true, SharingScope::Circle, &[peer], None).unwrap();
        let offer = sender.claim_live_offer(circle, peer, PlatformKind::Android, record.id, now + 1_000)
            .unwrap().unwrap();
        // Commit at the receiver and disconnect before sending the acknowledgement.
        receiver.accept_replica(&offer.state, Some(origin)).unwrap();
        // A retry while this peer had restricted Spaces cannot suppress a
        // subsequent deletion after its access changes again.
        sender.decline_replica(peer, record.id, offer.digest, unisync_protocol::ReplicaDeclineReason::Scope)
            .unwrap();
        let deleted = HlcTimestamp::new(510, 0, origin);
        sender.apply_mutation(&PasteMutation::Delete { item_id: record.id, hlc: deleted }, false).unwrap();
        assert!(sender.direct_history_replica(circle, peer, record.id, now).unwrap().is_none());
        assert!(sender.replica_for_recipient(circle, record.id, Some(peer)).unwrap().is_none());
        let (last, notices) = sender.pending_delete_notices(
            circle, peer, PlatformKind::Android, SPACE_MASK_DUAL, "", 32,
        ).unwrap();
        let notice = ReplicaDeleteNotice {
            item_id: record.id, origin, created: record.created_hlc, deleted,
            scope: SharingScope::Circle, space: SpaceId::Personal,
        };
        assert_eq!(notices, [notice]);
        assert_eq!(last, record.id.to_string());
        assert!(sender.pending_delete_notices(circle, peer, PlatformKind::Android, SPACE_MASK_DUAL, &last, 32)
            .unwrap().1.is_empty());
        assert!(sender.pending_delete_notices(circle, peer, PlatformKind::Android, SpaceId::Work.bit_mask(), "", 32)
            .unwrap().1.is_empty());
        let wire = WireMessage::ReplicaDeleteNotices(notices);
        let frame = unisync_protocol::encode_frame(&wire).unwrap();
        assert_eq!(unisync_protocol::decode_payload(&frame[4..]).unwrap(), wire);
        for withheld in ["private undo payload", "sensitive label", "VS Code", "content_hash", "representations"] {
            assert!(!frame.windows(withheld.len()).any(|w| w == withheld.as_bytes()));
        }
        assert!(!unseen.apply_delete_notice(circle, &notice, SPACE_MASK_DUAL).unwrap());
        assert!(unseen.get_item(record.id).unwrap().is_none());
        // An absent item must not acquire a queued mutation either.
        unseen.accept_replica(&offer.state, None).unwrap();
        assert!(!unseen.get_item(record.id).unwrap().unwrap().is_deleted);
        for invalid in [
            ReplicaDeleteNotice { origin: peer, ..notice },
            ReplicaDeleteNotice { created: deleted, ..notice },
            ReplicaDeleteNotice { scope: SharingScope::NonApple, ..notice },
            ReplicaDeleteNotice { space: SpaceId::Work, ..notice },
            ReplicaDeleteNotice { deleted: HlcTimestamp::new(u64::MAX, 0, peer), ..notice },
            ReplicaDeleteNotice { deleted: HlcTimestamp::new(499, 0, peer), ..notice },
        ] {
            assert!(!receiver.apply_delete_notice(circle, &invalid, SpaceId::Personal.bit_mask()).unwrap());
        }
        assert!(!receiver.apply_delete_notice(unisync_protocol::CircleId([9; 16]), &notice, SPACE_MASK_DUAL).unwrap());
        // Both Spaces must still be jointly permitted if a move interrupted syncing.
        receiver.apply_mutation(&PasteMutation::SetSpace {
            item_id: record.id, space_id: SpaceId::Work, hlc: HlcTimestamp::new(504, 0, peer),
        }, false).unwrap();
        for mask in [SpaceId::Work.bit_mask(), SpaceId::Personal.bit_mask()] {
            assert!(!receiver.apply_delete_notice(circle, &notice, mask).unwrap());
        }
        assert!(receiver.apply_delete_notice(circle, &notice, SPACE_MASK_DUAL).unwrap());
        assert!(!receiver.apply_delete_notice(circle, &notice, SPACE_MASK_DUAL).unwrap());
        assert!(receiver.get_item(record.id).unwrap().unwrap().is_deleted);
        assert!(sender.clipboard_delivery_acks(circle, record.id).unwrap().is_empty());
        receiver.apply_mutation(&PasteMutation::Restore {
            item_id: record.id, hlc: HlcTimestamp::new(520, 0, peer),
        }, false).unwrap();
        assert!(!receiver.apply_delete_notice(circle, &notice, SPACE_MASK_DUAL).unwrap());
        let restored = receiver.get_item(record.id).unwrap().unwrap();
        assert!(!restored.is_deleted);
        assert_eq!(restored.last_copied_hlc(), record.created_hlc);
        assert_eq!(restored.plain_text_preview(), record.plain_text_preview());
    }

    #[test]
    fn empty_clip_withholds_undo_metadata_until_scrubbed_on_direct_and_relay_paths() {
        let storage = Storage::open_in_memory(&[4; 32]).unwrap();
        let circle = replication_circle(&storage);
        let origin = DeviceId([4; 16]);
        let peer = DeviceId([5; 16]);
        let now = now_unix_ms();
        let record = make_text_record(origin, "", now, 0);
        let id = record.id;
        storage.insert_paste_with_offers(&record, &[], true, SharingScope::NonApple, &[], None).unwrap();
        for mutation in [
            PasteMutation::SetPinned { item_id: id, pinned: true, hlc: HlcTimestamp::new(now, 1, origin) },
            PasteMutation::Delete { item_id: id, hlc: HlcTimestamp::new(now, 2, origin) },
        ] {
            assert!(storage.apply_mutation(&mutation, false).unwrap());
        }
        let audience = ReplicaAudience::all();
        let direct = || storage.pending_replicas(circle, peer, PlatformKind::Android, &audience, "", 32).unwrap();
        let relay = || storage.pending_mailbox_replicas(circle, peer, PlatformKind::Android, "test", &audience, 32).unwrap();
        let notices = |platform| storage.pending_delete_notices(circle, peer, platform, audience.mask, "", 32).unwrap().1;
        assert!(direct().is_empty() && relay().is_empty());
        assert_eq!(notices(PlatformKind::Android).len(), 1);
        assert!(notices(PlatformKind::MacOs).is_empty());
        storage.run_gc(now + UNDO_GRACE_MS + 5_000, u64::MAX, u64::MAX).unwrap();
        assert!(notices(PlatformKind::Android).is_empty());
        let direct = direct();
        assert_eq!(direct.len(), 1);
        let state = &direct[0].1;
        assert!(state.base.is_deleted && state.base.representations.is_empty());
        assert_eq!(state.base.content_hash, [0; 32]);
        assert!(state.base.source_app_name.is_none());
        assert_eq!(relay().as_slice(), std::slice::from_ref(state));
    }

    #[test]
    fn late_direct_ack_allows_a_racing_delete_but_never_confirms_the_newer_revision() {
        let sender = Storage::open_in_memory(&[1; 32]).unwrap();
        let receiver = Storage::open_in_memory(&[2; 32]).unwrap();
        let circle = replication_circle(&sender);
        replication_circle(&receiver);
        let origin = DeviceId([1; 16]);
        let live = DeviceId([2; 16]);
        let history = DeviceId([3; 16]);
        let unseen = DeviceId([4; 16]);
        let record = make_text_record(origin, "delivered before deletion", 500, 0);
        sender.insert_paste_with_offers(&record, &[], true, SharingScope::Circle, &[live], None).unwrap();
        let now = now_unix_ms() as i64;
        let offer = sender.claim_live_offer(circle, live, PlatformKind::Linux, record.id, now).unwrap().unwrap();
        let (_, ack) = receiver.accept_replica(&offer.state, Some(origin)).unwrap();
        assert_eq!(ack, offer.digest);
        sender.apply_mutation(&PasteMutation::Delete {
            item_id: record.id, hlc: HlcTimestamp::new(501, 0, origin),
        }, false).unwrap();
        let pending = |peer| sender.pending_replicas(circle, peer, PlatformKind::Linux,
            &ReplicaAudience::all(), "", 8).unwrap();
        sender.acknowledge_replica(unseen, record.id, ack).unwrap();
        assert!(pending(unseen).is_empty(), "an unsolicited stale ACK cannot establish delivery");
        sender.finish_live_offer(live, record.id, &offer.capture_id, ack).unwrap();
        sender.acknowledge_direct_replica(history, record.id, ack).unwrap();
        assert!(sender.clipboard_delivery_acks(circle, record.id).unwrap().is_empty());
        for peer in [live, history] {
            assert_eq!(pending(peer).len(), 1, "a confirmed recipient still needs the delete");
            let delete = sender.direct_history_replica(circle, peer, record.id, now).unwrap().unwrap();
            let (_, newer) = receiver.accept_replica(&delete, None).unwrap();
            assert!(receiver.get_item(record.id).unwrap().unwrap().is_deleted);
            sender.acknowledge_direct_replica(peer, record.id, newer).unwrap();
            sender.acknowledge_direct_replica(peer, record.id, ack).unwrap();
            assert!(pending(peer).is_empty(), "older receipt must not replace the current one");
        }
        assert!(sender.direct_history_replica(circle, unseen, record.id, now).unwrap().is_none());
    }

    #[test]
    fn late_live_offers_only_coalesce_for_the_lagging_peer_and_keep_the_deadline() {
        let dir = tempdir().unwrap();
        let storage = Storage::open(dir.path().join("history.db"), &[1; 32]).unwrap();
        let circle = replication_circle(&storage);
        let from = DeviceId([1; 16]);
        let slow = DeviceId([2; 16]);
        let other = DeviceId([3; 16]);
        let first = make_text_record(from, "first", 500, 0);
        let last = make_text_record(from, "last", 501, 0);
        for record in [&first, &last] {
            storage.insert_paste_with_offers(record, &[], true, SharingScope::Circle, &[slow, other],
                Some("relay")).unwrap();
        }
        let now = now_unix_ms() as i64;
        let due = storage.due_live_offers(circle, slow, now, 8).unwrap();
        assert_eq!(due.iter().map(|row| row.0).collect::<Vec<_>>(), [first.id, last.id]);
        assert!(!storage.coalesce_late_live_offers(circle, slow, due[0].1, now).unwrap());
        let late = due[0].1 - 3_000;
        assert!(storage.coalesce_late_live_offers(circle, slow, due[0].1, late).unwrap());
        assert_eq!(storage.due_live_offers(circle, slow, late, 8).unwrap(), &due[1..]);
        assert_eq!(storage.due_live_offers(circle, other, late, 8).unwrap(), due);
        assert!(storage.direct_history_replica(circle, slow, first.id, late).unwrap().is_some());
        assert!(storage.direct_history_replica(circle, slow, last.id, late).unwrap().is_none());
        assert_eq!(storage.claim_browser_offers(circle, "relay", from, late, 8).unwrap().len(), 2);
        assert!(storage.due_live_offers(circle, slow, due[1].1, 8).unwrap().is_empty());
    }

    #[test]
    fn replication_live_history_race_lost_send_and_ack_survive_restart() {
        let dir = tempdir().unwrap();
        let sender_path = dir.path().join("sender.db");
        let receiver_path = dir.path().join("receiver.db");
        let sender = Storage::open(&sender_path, &[1; 32]).unwrap();
        let receiver = Storage::open(&receiver_path, &[2; 32]).unwrap();
        let circle = replication_circle(&sender);
        replication_circle(&receiver);
        let origin = DeviceId([1; 16]);
        let peer = DeviceId([2; 16]);
        let offline = DeviceId([3; 16]);
        let record = make_text_record(origin, "the live copy", 500, 0);
        sender.insert_paste_with_offers(&record, &[], true, SharingScope::Circle, &[peer], Some("relay"))
            .unwrap();
        let now = now_unix_ms() as i64;
        let direct_history = |storage: &Storage, recipient, at| {
            storage.direct_history_replica(circle, recipient, record.id, at).unwrap()
        };
        assert!(direct_history(&sender, peer, now).is_none());
        let historical = direct_history(&sender, offline, now).unwrap();
        assert!(matches!(receiver.accept_replica(&historical, None).unwrap().0, Some((_, false))));

        let claim = |storage: &Storage, at| {
            storage.claim_live_offer(circle, peer, PlatformKind::Linux, record.id, at).unwrap()
        };
        let lost_send = claim(&sender, now).unwrap();
        assert!(claim(&sender, now + 100).is_none());
        let received = claim(&sender, now + 2_300).unwrap();
        assert_eq!(received.capture_id, lost_send.capture_id);
        let (event, digest) = receiver.accept_replica(&received.state, Some(origin)).unwrap();
        assert!(matches!(event, Some((_, true))));
        assert_eq!(digest, received.digest);
        drop(sender);
        drop(receiver);

        let sender = Storage::open(&sender_path, &[1; 32]).unwrap();
        let receiver = Storage::open(&receiver_path, &[2; 32]).unwrap();
        let retry = claim(&sender, now + 4_600).unwrap();
        assert_eq!(retry.capture_id, received.capture_id);
        let (event, ack) = receiver.accept_replica(&retry.state, Some(origin)).unwrap();
        assert!(event.is_none());
        assert_eq!(ack, digest);
        assert!(claim(&sender, now + 7_000).is_none(), "three attempts is the limit");
        assert!(direct_history(&sender, peer, now + 7_000).is_some());
        sender.finish_live_offer(peer, record.id, &retry.capture_id, ack).unwrap();
        assert!(sender.pending_replicas(circle, peer, PlatformKind::Linux, &ReplicaAudience::all(), "", 32).unwrap().is_empty());
        // Native peer ACK must NOT starve the Web Companion browser relay offer!
        let browser_offers = sender
            .claim_browser_offers(circle, "relay", origin, now, 8)
            .unwrap();
        assert_eq!(browser_offers.len(), 1);
        assert_eq!(browser_offers[0].1.id, record.id);
        sender
            .finish_browser_offer(record.id, &browser_offers[0].0.to_string())
            .unwrap();
        assert!(sender
            .claim_browser_offers(circle, "relay", origin, now + 16_000, 8)
            .unwrap()
            .is_empty());

        let older_item = make_text_record(origin, "older different item", 499, 0);
        let older_state = ReplicaState { scope: SharingScope::Circle, base: older_item, mutations: vec![] };
        assert!(matches!(receiver.accept_replica(&older_state, Some(origin)).unwrap().0, Some((_, false))));

        // A repeat copy can promote the same UUID, but gets its own live receipt.
        let repeated = make_text_record(origin, "the live copy", 501, 0);
        assert!(matches!(
            sender.insert_paste_with_offers(&repeated, &[], true, SharingScope::Circle, &[peer], None).unwrap(),
            InsertOutcome::PromotedExisting(ref row) if row.id == record.id
        ));
        sender.finish_live_offer(peer, record.id, &retry.capture_id, digest).unwrap();
        let promotion = claim(&sender, now_unix_ms() as i64).unwrap();
        assert_ne!(promotion.capture_id, retry.capture_id);
        assert!(matches!(receiver.accept_replica(&promotion.state, Some(origin)).unwrap().0, Some((_, true))));
        assert!(receiver.accept_replica(&historical, Some(origin)).unwrap().0.is_none());
    }

    #[test]
    fn replication_legacy_blob_migration_preserves_only_known_item_access_for_existing_peers() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("legacy.db");
        let old = Storage::open(&path, &[1; 32]).unwrap();
        let identity = crate::crypto::DeviceIdentity::generate();
        let old_peer = crate::crypto::DeviceIdentity::generate();
        let profile = |identity: &crate::crypto::DeviceIdentity| DeviceProfile {
            device_id: identity.device_id(),
            device_name: "Test member".into(),
            platform: PlatformKind::Linux,
            os_version: String::new(),
            app_version: String::new(),
            ed25519_pub: identity.ed25519_public_bytes(),
            x25519_pub: identity.x25519_public_bytes(),
            iroh_node_id: None,
            endpoints: Vec::new(),
            allowed_spaces: unisync_protocol::SPACE_MASK_DUAL,
        };
        let mut membership = crate::circle::CircleManager::create(&identity, profile(&identity)).unwrap();
        membership.add_member(&identity, profile(&old_peer)).unwrap();
        old.save_circle_snapshot(membership.snapshot()).unwrap();
        let origin = identity.device_id();
        let bytes = b"data";
        let hash = *blake3::hash(bytes).as_bytes();
        let local_blob = dir.path().join("existing.bin");
        std::fs::write(&local_blob, bytes).unwrap();
        let mut file = make_text_record(origin, "existing file", 500, 0);
        file.primary_type = PasteType::File;
        file.representations.push(PasteRepresentation {
            rep_type: PasteType::File,
            mime_type: "application/octet-stream".into(),
            size_bytes: 4,
            inline_data: None,
            blob_ref: Some(BlobRef {
                blob_hash: hash,
                total_size_bytes: 4,
                file_name: Some("existing.bin".into()),
                image_width: None,
                image_height: None,
                thumbnail_bytes: None,
                file_manifest: Vec::new(),
            }),
        });
        old.insert_or_merge_paste(&file, &[(1, local_blob)], false).unwrap();
        old.conn.lock().unwrap().execute(
            "DELETE FROM kv_config WHERE key = 'legacy_blob_access_migrated'", [],
        ).unwrap();
        drop(old);

        let storage = Storage::open(&path, &[1; 32]).unwrap();
        let circle = membership.circle_id();
        let peer = old_peer.device_id();
        let may_serve = |id, device, platform, hash| {
            storage.may_serve_replica_blob(circle, device, platform, id, hash).unwrap()
        };
        assert!(may_serve(file.id, peer, PlatformKind::Linux, &hash));
        let blobs = crate::blob_store::BlobStore::new(dir.path().join("blobs"), [7; 32]).unwrap();
        let local_ref = storage.find_local_ref_path(&hash).unwrap().unwrap();
        let (chunk, size, eof) = blobs.read_chunk(&hash, Some(&local_ref), 0, 4).unwrap();
        assert_eq!((chunk.as_slice(), size, eof), (bytes.as_slice(), 4, true));
        assert!(!may_serve(file.id, peer, PlatformKind::Linux, &[8; 32]));
        assert!(storage.items_newer_than(&[], 20).unwrap().is_empty());

        let newcomer = crate::crypto::DeviceIdentity::generate();
        membership.add_member(&identity, profile(&newcomer)).unwrap();
        storage.save_circle_snapshot(membership.snapshot()).unwrap();
        assert!(!may_serve(file.id, newcomer.device_id(), PlatformKind::Linux, &hash));

        let mut private = file.clone();
        private.id = Uuid::now_v7();
        storage.insert_scoped_paste(&private, &[], true, SharingScope::Local).unwrap();
        assert!(!may_serve(private.id, peer, PlatformKind::Linux, &hash));
        let mut restricted = file.clone();
        restricted.id = Uuid::now_v7();
        storage.insert_scoped_paste(&restricted, &[], true, SharingScope::NonApple).unwrap();
        assert!(may_serve(restricted.id, peer, PlatformKind::Linux, &hash));
        assert!(!may_serve(restricted.id, peer, PlatformKind::MacOs, &hash));

        storage.apply_mutation(&PasteMutation::Delete {
            item_id: file.id, hlc: HlcTimestamp::new(550, 0, origin),
        }, true).unwrap();
        assert!(!may_serve(file.id, peer, PlatformKind::Linux, &hash));
        assert!(storage.restore_local_only_deleted(file.id).unwrap());
        assert!(may_serve(file.id, peer, PlatformKind::Linux, &hash));
    }

    #[test]
    fn replication_deduplicates_exact_rich_text_and_bounds_delivery_payloads() {
        let storage = Storage::open_in_memory(&[7; 32]).unwrap();
        let circle = replication_circle(&storage);
        let origin = DeviceId([1; 16]);
        let first = make_text_record(origin, "same text", 400, 0);
        let rich_record = |mut record: PasteRecord, html: &str| {
            record.content_hash = text_content_hash(b"same text", [(PasteType::Html, html)]);
            record.primary_type = PasteType::Html;
            record.representations.push(PasteRepresentation {
                rep_type: PasteType::Html,
                mime_type: "text/html".into(),
                inline_data: Some(html.as_bytes().to_vec()),
                blob_ref: None,
                size_bytes: html.len() as u64,
            });
            record
        };
        let first = rich_record(first, "<b>same text</b>");
        let second = rich_record(make_text_record(origin, "same text", 401, 0), "<i>same text</i>");
        for record in [&first, &second] {
            assert!(matches!(storage.insert_scoped_paste(record, &[], true, SharingScope::Circle).unwrap(),
                InsertOutcome::Inserted(_)));
        }
        let third = rich_record(make_text_record(origin, "same text", 402, 0), "<i>same text</i>");
        assert!(matches!(storage.insert_scoped_paste(&third, &[], true, SharingScope::Circle).unwrap(),
            InsertOutcome::PromotedExisting(record) if record.id == second.id));

        let oversized = make_text_record(origin, &"x".repeat(256 * 1024), 403, 0);
        assert!(storage.insert_scoped_paste(&oversized, &[], true, SharingScope::Circle).is_err());
        assert!(storage.get_item(oversized.id).unwrap().is_none());
        assert!(storage.replica_for_delivery(circle, oversized.id).unwrap().is_none());
    }

    #[test]
    fn replication_gc_discards_expired_payloads_and_preserves_retained_backfill() {
        use unisync_protocol::PlatformKind;

        let storage = Storage::open_in_memory(&[9; 32]).unwrap();
        let circle = replication_circle(&storage);
        let origin = DeviceId([1; 16]);
        let already_synced = DeviceId([2; 16]);
        let newly_paired = DeviceId([3; 16]);
        let mut expired = make_text_record(origin, "expired shared clipboard", 100, 0);
        expired.expires_at_ms = Some(200);
        let retained = make_text_record(origin, "retained shared clipboard", 300, 0);
        for item in [&expired, &retained] {
            storage
                .insert_scoped_paste(item, &[], true, SharingScope::Circle)
                .unwrap();
        }

        let stale = storage.replica_for_delivery(circle, expired.id).unwrap().unwrap();
        let (_, digest) = storage.accept_replica(&stale, None).unwrap();
        storage.acknowledge_replica(already_synced, expired.id, digest).unwrap();
        storage.run_gc(400, 1_000, u64::MAX).unwrap();

        assert!(storage.get_item(expired.id).unwrap().is_none());
        assert!(storage.replica_for_delivery(circle, expired.id).unwrap().is_none());
        let payload_retained: bool = storage.conn.lock().unwrap().query_row(
            "SELECT EXISTS(SELECT 1 FROM replica_state WHERE item_id = ?1)",
            [expired.id.to_string()],
            |row| row.get(0),
        ).unwrap();
        assert!(!payload_retained);
        let pending = storage
            .pending_replicas(
                circle,
                newly_paired,
                PlatformKind::Linux,
                &ReplicaAudience::all(),
                "",
                8,
            )
            .unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].1.base.id, retained.id);
        assert!(matches!(storage.accept_replica(&stale, Some(origin)), Err(StorageError::ReplicaEvicted)));
        assert!(storage.get_item(expired.id).unwrap().is_none());
    }

    #[test]
    fn tagged_message_codes_expire_in_both_cleanup_paths() {
        use unisync_protocol::{OtpChannel, OtpInfo};

        let origin = DeviceId([1; 16]);
        let expiry = 200;
        for run_retention in [false, true] {
            let storage = Storage::open_in_memory(&[9; 32]).unwrap();
            let mut ids = Vec::new();
            for (channel, code) in [
                (OtpChannel::Sms, "482910"),
                (OtpChannel::Email, "482911"),
                (OtpChannel::Imap, "482912"),
            ] {
                let mut record = make_text_record(origin, code, 100, 0);
                record.expires_at_ms = Some(expiry);
                record.otp_info = Some(OtpInfo {
                    code: code.into(),
                    normalized_code: code.into(),
                    service_name: None,
                    domain_hint: None,
                    channel,
                    sender_label: None,
                    confidence: 95,
                    consumed_at_ms: None,
                    badge_expires_at_ms: None,
                });
                storage.insert_scoped_paste(&record, &[], true, SharingScope::Local).unwrap();
                assert!(storage.apply_mutation(&PasteMutation::SetTags {
                    item_id: record.id,
                    tags: vec!["tagged".into()],
                    hlc: HlcTimestamp::new(150, 0, origin),
                }, false).unwrap());
                let stored = storage.get_item(record.id).unwrap().unwrap();
                assert_eq!(stored.expires_at_ms, Some(expiry));
                assert_eq!(stored.tags, ["tagged"]);
                ids.push(record.id);
            }
            let expired = if run_retention {
                storage.run_gc_with_expirations(expiry, 1_000, u64::MAX, Some(origin)).unwrap().expired
            } else {
                storage.purge_expired_items(expiry).unwrap()
            };
            assert_eq!(expired.len(), ids.len());
            for id in ids {
                assert!(expired.contains(&(id, true)));
                assert!(storage.get_item(id).unwrap().is_none());
            }
        }
    }

    #[test]
    fn replication_repairs_older_gaps_across_pages_and_recipient_restarts() {
        use unisync_protocol::PlatformKind;

        let dir = tempdir().unwrap();
        let path = dir.path().join("replication.db");
        let storage = Storage::open(&path, &[9; 32]).unwrap();
        let circle = replication_circle(&storage);
        let origin = DeviceId([1; 16]);
        let peer = DeviceId([2; 16]);
        let other = DeviceId([3; 16]);
        let receiver = Storage::open_in_memory(&[7; 32]).unwrap();
        replication_circle(&receiver);
        let latest = now_unix_ms() + 20_000;
        let records: Vec<_> = (0..503).map(|i| {
            let row = make_text_record(origin, &format!("record {i}"), latest, i);
            storage.insert_scoped_paste(&row, &[], true, SharingScope::Circle).unwrap();
            row
        }).collect();
        let last = records.last().unwrap();
        let state = storage.replica_for_delivery(circle, last.id).unwrap().unwrap();
        let (_, digest) = receiver.accept_replica(&state, None).unwrap();
        storage.acknowledge_replica(peer, last.id, digest).unwrap();
        assert_eq!(receiver.get_sync_cursors().unwrap()[0].1, last.updated_hlc);

        let deleted = records[0].id;
        let before_delete = storage.replica_for_delivery(circle, deleted).unwrap().unwrap();
        let (_, digest) = receiver.accept_replica(&before_delete, None).unwrap();
        storage.acknowledge_replica(peer, deleted, digest).unwrap();
        storage.apply_mutation(&PasteMutation::Delete {
            item_id: deleted,
            hlc: HlcTimestamp::new(latest, 503, origin),
        }, false).unwrap();
        let first = storage.pending_replicas(circle, peer, PlatformKind::Linux, &ReplicaAudience::all(), "", 32).unwrap();
        assert_eq!(first.len(), 32);
        for (_, state) in &first {
            let (_, digest) = receiver.accept_replica(state, None).unwrap();
            storage.acknowledge_replica(peer, state.base.id, digest).unwrap();
        }
        drop(storage);

        let storage = Storage::open(&path, &[9; 32]).unwrap();
        assert!(storage.restored_clock(origin).unwrap().tick() > HlcTimestamp::new(latest, 503, origin));
        let mut remaining = 0;
        loop {
            let page = storage.pending_replicas(circle, peer, PlatformKind::Linux, &ReplicaAudience::all(), "", 32).unwrap();
            if page.is_empty() { break; }
            remaining += page.len();
            for (_, state) in page {
                let (changed, digest) = receiver.accept_replica(&state, None).unwrap();
                assert!(changed.is_some());
                assert!(receiver.accept_replica(&state, None).unwrap().0.is_none());
                storage.acknowledge_replica(peer, state.base.id, digest).unwrap();
            }
        }
        assert_eq!(remaining, 470);
        assert!(receiver.get_item(deleted).unwrap().unwrap().is_deleted);
        assert_eq!(
            storage
                .pending_replicas(
                    circle,
                    other,
                    PlatformKind::Linux,
                    &ReplicaAudience::all(),
                    "",
                    600
                )
                .unwrap()
                .len(),
            502
        );

        // A previous ACK must never satisfy a new revision of the same item.
        storage.apply_mutation(&PasteMutation::SetPinned {
            item_id: last.id,
            pinned: true,
            hlc: HlcTimestamp::new(latest, 504, origin),
        }, false).unwrap();
        storage.acknowledge_replica(peer, last.id, digest).unwrap();
        assert_eq!(
            storage
                .pending_replicas(
                    circle,
                    peer,
                    PlatformKind::Linux,
                    &ReplicaAudience::all(),
                    "",
                    32
                )
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn mixed_version_upgrade_quarantines_old_work_bridge_without_blocking_native_personal() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("upgrade.db");
        let storage = Storage::open(&path, &[5; 32]).unwrap();
        replication_circle(&storage);
        let origin = DeviceId([1; 16]);
        let now = now_unix_ms();
        let mut old = make_text_record(origin, "old bridge", now, 0);
        old.expires_at_ms = Some(now + 900_000);
        let incoming = ReplicaState {
            scope: SharingScope::Circle,
            mutations: vec![PasteMutation::SetSpace {
                item_id: old.id,
                space_id: SpaceId::Personal,
                hlc: old.updated_hlc,
            }],
            base: old.clone(),
        };
        storage.accept_replica(&incoming, None).unwrap();
        let mut native = make_text_record(origin, "native", now, 1);
        native.expires_at_ms = old.expires_at_ms;
        storage
            .insert_scoped_paste(&native, &[], true, SharingScope::Circle)
            .unwrap();
        // Recreate the 0.8.0 schema and its loss of the inbound marker.
        storage.conn.lock().unwrap().execute_batch(
            "UPDATE paste_items SET is_bridged = 0; ALTER TABLE paste_items DROP COLUMN received_bridge;"
        ).unwrap();
        drop(storage);
        let reopened = Storage::open(&path, &[5; 32]).unwrap();
        assert_eq!(reopened.outbound_space(old.id).unwrap(), None);
        assert_eq!(
            reopened.outbound_space(native.id).unwrap(),
            Some(SpaceId::Personal)
        );
    }

    #[test]
    fn mixed_version_promoted_legacy_bridges_stay_private_on_receive_and_upgrade() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("promoted.db");
        let old = Storage::open(&path, &[5; 32]).unwrap();
        let circle = replication_circle(&old);
        let live = Storage::open_in_memory(&[6; 32]).unwrap();
        replication_circle(&live);
        let origin = DeviceId([1; 16]);
        let copier = DeviceId([2; 16]);
        let peer = DeviceId([3; 16]);
        let now = now_unix_ms();
        let mut ids = vec![];
        for prior_promotions in [0, 1] {
            let mut base = make_text_record(origin, "private", now, 0);
            base.updated_hlc = HlcTimestamp::new(now, prior_promotions, origin);
            base.expires_at_ms = Some(now + 900_000);
            let id = base.id;
            let bridge = ReplicaState {
                scope: SharingScope::Circle,
                mutations: vec![PasteMutation::SetSpace {
                    item_id: id,
                    space_id: SpaceId::Personal,
                    hlc: base.updated_hlc,
                }],
                base,
            };
            old.accept_replica(&bridge, None).unwrap();
            // 0.8.0 had no inbound marker. A re-copy advances the base only.
            old.conn.lock().unwrap().execute(
                "UPDATE paste_items SET received_bridge = 0, is_bridged = 0 WHERE id = ?1",
                [id.to_string()],
            ).unwrap();
            old.promote_item_with_offers(id, HlcTimestamp::new(now, 2, copier),
                Uuid::now_v7(), &[peer], Some("web")).unwrap();
            let promoted = old.replica_for_delivery(circle, id).unwrap().unwrap();
            live.accept_replica(&promoted, Some(copier)).unwrap();
            ids.push(id);
        }
        old.conn.lock().unwrap().execute_batch(
            "ALTER TABLE paste_items DROP COLUMN received_bridge;"
        ).unwrap();
        drop(old);
        let reopened = Storage::open(&path, &[5; 32]).unwrap();
        for storage in [&live, &reopened] {
            for &id in &ids {
                assert_eq!(storage.outbound_space(id).unwrap(), None);
            }
            assert!(storage.pending_replicas(circle, peer, PlatformKind::Android,
                &ReplicaAudience::all(), "", 8).unwrap().is_empty());
            assert!(storage.pending_mailbox_replicas(circle, peer, PlatformKind::Android,
                "test", &ReplicaAudience::all(), 8).unwrap().is_empty());
            assert!(storage.claim_browser_offers(circle, "web", copier, now_unix_ms() as i64,
                8).unwrap().is_empty());
        }
    }

    #[test]
    fn mixed_version_returning_bridge_acks_wire_revision_but_preserves_native_item() {
        let storage = Storage::open_in_memory(&[7; 32]).unwrap();
        let circle = replication_circle(&storage);
        let origin = DeviceId([1; 16]);
        let sender = DeviceId([2; 16]);
        let now = now_unix_ms();
        for (source, target) in [(SpaceId::Work, SpaceId::Personal), (SpaceId::Personal, SpaceId::Work)] {
            let base = make_text_record(origin, source.as_str(), now, 0);
            let id = base.id;
            storage.insert_paste_inner(&base, &[], &PasteSideIndex::default(), true,
                SharingScope::Circle, &[], None, 0, Some((source, false))).unwrap();
            let native = storage.replica_for_delivery(circle, id).unwrap().unwrap();
            let mut projected = native.clone();
            projected.base.updated_hlc = HlcTimestamp::new(now, 2, sender);
            projected.base.expires_at_ms = Some(now + 900_000);
            projected.mutations = vec![
                PasteMutation::SetPinned { item_id: id, pinned: true, hlc: HlcTimestamp::new(now, 1, sender) },
                PasteMutation::SetSpace { item_id: id, space_id: target, hlc: projected.base.updated_hlc },
            ];
            let mut bytes = Vec::new();
            ciborium::into_writer(&projected, &mut bytes).unwrap();
            let (changed, digest) = storage.accept_replica_with_bridge(&projected, Some(sender), true, None).unwrap();
            assert_eq!(digest, *blake3::hash(&bytes).as_bytes());
            assert!(changed.is_none());
            assert_eq!(storage.get_item(id).unwrap(), Some(base));
            assert_eq!(storage.outbound_space(id).unwrap(), Some(source));
            assert_eq!(storage.replica_for_delivery(circle, id).unwrap(), Some(native));
        }
    }

    #[test]
    fn mixed_version_role_filters_run_before_both_page_limits() {
        let storage = Storage::open_in_memory(&[9; 32]).unwrap();
        let circle = replication_circle(&storage);
        let peer = DeviceId([2; 16]);
        let mut ids = Vec::new();
        for index in 0..12 {
            let mut record =
                make_text_record(DeviceId([1; 16]), &format!("record {index}"), 500, index);
            record.id = Uuid::from_u128(index as u128 + 1);
            storage
                .insert_scoped_paste(&record, &[], true, SharingScope::Circle)
                .unwrap();
            if index < 11 {
                storage
                    .set_item_space(record.id, SpaceId::Work, false)
                    .unwrap();
            }
            ids.push(record.id);
        }
        let check = |mask, grants, expected| {
            let audience = ReplicaAudience { mask, grants };
            let direct = storage
                .pending_replicas(circle, peer, PlatformKind::Android, &audience, "", 1)
                .unwrap();
            let mailbox = storage
                .pending_mailbox_replicas(circle, peer, PlatformKind::Android, "test", &audience, 1)
                .unwrap();
            assert_eq!(direct.first().map(|(_, state)| state.base.id), expected);
            assert_eq!(mailbox.first().map(|state| state.base.id), expected);
        };
        check(1, vec![], Some(ids[11]));
        check(2, vec![], Some(ids[0]));
        check(1, vec![ids[7]], Some(ids[7]));
        check(0, vec![], None);
    }

    #[test]
    fn replication_keeps_private_and_unscoped_rows_out_of_direct_and_mailbox_replay() {
        use unisync_protocol::PlatformKind;

        let dir = tempdir().unwrap();
        let path = dir.path().join("privacy.db");
        let storage = Storage::open(&path, &[9; 32]).unwrap();
        let circle = replication_circle(&storage);
        let origin = DeviceId([1; 16]);
        let peer = DeviceId([2; 16]);
        let legacy = make_text_record(origin, "private or public legacy item", 500, 0);
        storage.insert_or_merge_paste(&legacy, &[], false).unwrap();
        let private = make_text_record(origin, "same text", 501, 0);
        let skip = make_text_record(origin, "same text", 502, 0);
        let public = make_text_record(origin, "same text", 503, 0);
        for (record, scope) in [(&private, SharingScope::Local), (&skip, SharingScope::NonApple),
            (&public, SharingScope::Circle)] {
            assert!(matches!(storage.insert_scoped_paste(record, &[], true, scope).unwrap(),
                InsertOutcome::Inserted(_)));
            storage.apply_mutation(&PasteMutation::SetPinned {
                item_id: record.id,
                pinned: true,
                hlc: HlcTimestamp::new(504, 0, peer),
            }, false).unwrap();
        }
        storage.advance_mailbox("example route", 42).unwrap();
        drop(storage);

        let storage = Storage::open(&path, &[9; 32]).unwrap();
        assert_eq!(storage.mailbox_checkpoint("example route").unwrap(), 42);
        assert_eq!(storage.all_visible_items().unwrap().len(), 4);
        let apple = storage.pending_replicas(circle, peer, PlatformKind::MacOs, &ReplicaAudience::all(), "", 20).unwrap();
        assert_eq!(apple.iter().map(|(_, s)| s.base.id).collect::<Vec<_>>(), vec![public.id]);
        let android = storage.pending_replicas(circle, peer, PlatformKind::Android, &ReplicaAudience::all(), "", 20).unwrap();
        assert_eq!(android.len(), 2);
        let offline = storage
            .pending_mailbox_replicas(
                circle,
                peer,
                PlatformKind::Ios,
                "route",
                &ReplicaAudience::all(),
                8,
            )
            .unwrap();
        assert_eq!(offline.len(), 1);
        assert_eq!(offline[0].base.id, public.id);
        storage.mark_mailbox_uploaded("route", &offline[0]).unwrap();
        assert!(storage.pending_mailbox_replicas(circle, peer, PlatformKind::Ios, "route", &ReplicaAudience::all(), 8).unwrap().is_empty());
        storage.apply_mutation(&PasteMutation::Delete {
            item_id: public.id,
            hlc: HlcTimestamp::new(505, 0, origin),
        }, true).unwrap();
        assert!(storage.pending_replicas(circle, peer, PlatformKind::MacOs, &ReplicaAudience::all(), "", 20).unwrap().is_empty());
        assert!(!storage.get_item(public.id).unwrap().unwrap().is_deleted);
        assert!(storage.restore_local_only_deleted(public.id).unwrap());
        assert_eq!(storage.items_newer_than(&[], 20).unwrap()[0].id, public.id);
    }

    #[test]
    fn replication_merges_out_of_order_fields_and_equal_version_conflicts() {
        let left = Storage::open_in_memory(&[7; 32]).unwrap();
        let right = Storage::open_in_memory(&[8; 32]).unwrap();
        let circle = replication_circle(&left);
        replication_circle(&right);
        let origin = DeviceId([1; 16]);
        let base = make_text_record(origin, "copy", 400, 0);
        let mut first = ReplicaState {
            scope: SharingScope::Circle,
            base: base.clone(),
            mutations: vec![
                PasteMutation::Delete { item_id: base.id, hlc: HlcTimestamp::new(500, 0, origin) },
                PasteMutation::SetPinned { item_id: base.id, pinned: true, hlc: HlcTimestamp::new(450, 0, origin) },
            ],
        };
        let mut second = ReplicaState {
            scope: SharingScope::Circle,
            base: base.clone(),
            mutations: vec![PasteMutation::SetPinned {
                item_id: base.id, pinned: false, hlc: HlcTimestamp::new(450, 0, origin),
            }],
        };
        second.base.source_app_name = Some("equal-clock divergent metadata".into());
        left.accept_replica(&first, None).unwrap();
        left.accept_replica(&second, None).unwrap();
        right.accept_replica(&second, None).unwrap();
        right.accept_replica(&first, None).unwrap();
        let merged = left.replica_for_delivery(circle, base.id).unwrap().unwrap();
        assert_eq!(merged, right.replica_for_delivery(circle, base.id).unwrap().unwrap());
        assert!(left.get_item(base.id).unwrap().unwrap().is_deleted);
        assert_eq!(merged.mutations.len(), 2);
        first.scope = SharingScope::NonApple;
        assert!(left.accept_replica(&first, None).is_err());

        let legacy = make_text_record(origin, "legacy", 100, 0);
        let delete = PasteMutation::Delete { item_id: legacy.id, hlc: HlcTimestamp::new(120, 0, origin) };
        assert!(!left.apply_mutation_inner(&delete, false, true).unwrap());
        left.insert_or_merge_paste(&legacy, &[], false).unwrap();
        assert!(left.get_item(legacy.id).unwrap().unwrap().is_deleted);
        assert!(left.replica_for_delivery(circle, legacy.id).unwrap().is_none());
    }
    #[test]
    fn legacy_bundle_reference_migrates_without_changing_record() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("original");
        std::fs::write(&path, b"source").unwrap();
        let hash = *blake3::hash(b"source").as_bytes();
        let db = dir.path().join("legacy.db");
        let key = [42; 32];
        let storage = Storage::open(&db, &key).unwrap();
        let mut rec = make_text_record(DeviceId::from_ed25519_pub(&[4; 32]), "bundle", 1, 0);
        rec.primary_type = PasteType::File;
        rec.representations[0].rep_type = PasteType::File;
        rec.representations[0].inline_data = None;
        let mut manifest = Vec::new();
        for index in 0..2048 {
            manifest.push(unisync_protocol::FileEntry {
                relative_path: format!("root/{index}"),
                size_bytes: 6,
                blake3: hash,
                is_dir: false,
                unix_mode: None,
            });
        }
        rec.representations[0].blob_ref = Some(unisync_protocol::BlobRef {
            blob_hash: rec.content_hash,
            total_size_bytes: 6 * 2048,
            file_name: None,
            image_width: None,
            image_height: None,
            thumbnail_bytes: None,
            file_manifest: manifest,
        });
        storage.insert_or_merge_paste(&rec, &[], true).unwrap();
        {
            let conn = storage.conn.lock().unwrap();
            conn.execute(
                "UPDATE paste_representations SET local_ref_path=?1",
                [path.to_str().unwrap()],
            )
            .unwrap();
            conn.execute_batch("DROP TABLE component_sources; DELETE FROM kv_config WHERE key='component_sources_v1';").unwrap();
        }
        drop(storage);
        for _ in 0..2 {
            let storage = Storage::open(&db, &key).unwrap();
            assert_eq!(
                storage.find_local_ref_path(&hash).unwrap().as_ref(),
                Some(&path)
            );
            assert_eq!(storage.get_item(rec.id).unwrap().unwrap(), rec);
        }
        let frame =
            unisync_protocol::encode_frame(&unisync_protocol::WireMessage::PushPaste(rec.clone()))
                .unwrap();
        assert!(frame.len() > 64 * 1024);
        assert_eq!(
            unisync_protocol::decode_payload(&frame[4..]).unwrap(),
            unisync_protocol::WireMessage::PushPaste(rec)
        );
    }

    #[test]
    fn sqlcipher_encrypts_file_fts5_search_and_crdt_mutations_work() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("unisync.db");
        let key = [0x33u8; 32];
        let dev = DeviceId([1u8; 16]);

        let storage = Storage::open(&db_path, &key).unwrap();
        let rec = make_text_record(dev, "UniSync encrypted clipboard test 日本語", 10_000, 1);
        let outcome = storage.insert_or_merge_paste(&rec, &[], true).unwrap();
        assert!(matches!(outcome, InsertOutcome::Inserted(_)));

        // Duplicate within 24h promotes rather than duplicating
        let dup = make_text_record(dev, "UniSync encrypted clipboard test 日本語", 20_000, 1);
        let outcome2 = storage.insert_or_merge_paste(&dup, &[], true).unwrap();
        assert!(matches!(outcome2, InsertOutcome::PromotedExisting(_)));
        assert_eq!(storage.all_visible_items().unwrap().len(), 1);

        // FTS5 search matches English prefix & CJK
        let hits = storage
            .search_items(&SearchFilter {
                query: Some("encrypt 日本".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(hits.len(), 1);

        // Pin & Tag mutation synced via HLC
        storage
            .apply_mutation(
                &PasteMutation::SetPinned {
                    item_id: rec.id,
                    pinned: true,
                    hlc: HlcTimestamp::new(30_000, 1, dev),
                },
                false,
            )
            .unwrap();
        storage
            .apply_mutation(
                &PasteMutation::SetTags {
                    item_id: rec.id,
                    tags: vec!["important".into()],
                    hlc: HlcTimestamp::new(30_000, 2, dev),
                },
                false,
            )
            .unwrap();
        let loaded = storage.get_item(rec.id).unwrap().unwrap();
        assert!(loaded.is_pinned);
        assert_eq!(loaded.tags, vec!["important"]);

        // Durable task survives restart reconciliation
        let task_id = storage
            .enqueue_task(&TaskKind::SyncPushPaste { item_id: rec.id }, 0)
            .unwrap();
        let claimed = storage.claim_due_tasks(100, 5).unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].id, task_id);
        drop(storage);

        // On disk with SQLCipher, raw file must NOT begin with "SQLite format 3" or contain plaintext
        #[cfg(feature = "sqlcipher")]
        {
            let raw_db = std::fs::read(&db_path).unwrap();
            assert!(!raw_db.starts_with(b"SQLite format 3"));
            assert!(!raw_db.windows(9).any(|w| w == b"encrypted"));
            // Wrong key must fail to open!
            assert!(Storage::open(&db_path, &[0x99u8; 32]).is_err());
        }

        // Reopen with correct key -> interrupted task is automatically recovered back to PENDING!
        let reopened = Storage::open(&db_path, &key).unwrap();
        let recovered = reopened.claim_due_tasks(now_unix_ms() + 1000, 5).unwrap();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].id, task_id);
    }

    #[test]
    fn sqlcipher_concurrent_opens_are_thread_safe() {
        let dir = tempfile::tempdir().unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(12));
        let mut handles = Vec::new();
        for idx in 0..12u8 {
            let db_path = dir.path().join(format!("concurrent_{idx}.db"));
            let barrier = barrier.clone();
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                let key = [idx.wrapping_add(1); 32];
                let storage = Storage::open(&db_path, &key).expect("concurrent Storage::open");
                storage
                    .write_config("ping", &format!("ok-{idx}"))
                    .expect("write_config");
                assert_eq!(
                    storage.read_config("ping").unwrap().as_deref(),
                    Some(format!("ok-{idx}").as_str())
                );
            }));
        }
        for h in handles {
            h.join().expect("thread join");
        }
    }

    fn make_file_record(
        dev: DeviceId,
        rel_path: &str,
        bytes: &[u8],
        is_dir: bool,
        phys_ms: u64,
        logical: u32,
        source_app: Option<&str>,
    ) -> PasteRecord {
        let hash = if is_dir {
            [0u8; 32]
        } else {
            *blake3::hash(bytes).as_bytes()
        };
        let size = if is_dir { 0 } else { bytes.len() as u64 };
        PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: dev,
            created_hlc: HlcTimestamp::new(phys_ms, logical, dev),
            updated_hlc: HlcTimestamp::new(phys_ms, logical, dev),
            copied_hlc: None,
            primary_type: PasteType::File,
            content_hash: hash,
            representations: vec![PasteRepresentation {
                rep_type: PasteType::File,
                mime_type: "application/octet-stream".into(),
                inline_data: None,
                blob_ref: Some(BlobRef {
                    blob_hash: hash,
                    total_size_bytes: size,
                    file_name: Some(rel_path.to_string()),
                    image_width: None,
                    image_height: None,
                    thumbnail_bytes: None,
                    file_manifest: vec![unisync_protocol::FileEntry {
                        relative_path: rel_path.to_string(),
                        size_bytes: size,
                        blake3: hash,
                        is_dir,
                        unix_mode: None,
                    }],
                }),
                size_bytes: size,
            }],
            source_app_id: source_app.map(str::to_string),
            source_app_name: source_app.map(str::to_string),
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: vec![],
            ocr_text: None,
            url_title: None,
            total_size_bytes: size,
            expires_at_ms: None,
            relay_seen: vec![dev],
            otp_info: None,
        }
    }

    #[test]
    fn upgrade_keeps_legacy_team_files_out_of_copy_history_matching() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("upgrade.db");
        let local = DeviceId([1; 16]);
        let now = now_unix_ms();
        let private = make_file_record(local, "private.txt", b"private", false, now - 100, 0, None);
        let staged = make_file_record(local, "team.txt", b"team", false, now, 0, None);
        {
            let storage = Storage::open(&db, &[12; 32]).unwrap();
            for (record, captured) in [(&private, true), (&staged, false)] {
                let extra = PasteSideIndex { stored_media_bytes: Some(record.total_size_bytes), ..Default::default() };
                storage.insert_paste_inner(record, &[], &extra, captured, SharingScope::Local, &[], None, 0, None).unwrap();
            }
            storage.with_conn(|conn| {
                conn.execute_batch("DROP TABLE team_staged_clips; DELETE FROM kv_config WHERE key='team_staged_clips_v1';")?;
                Ok(())
            }).unwrap();
        }
        let storage = Storage::open(&db, &[12; 32]).unwrap();
        assert!(storage.visible_item(staged.id).unwrap().is_some());
        assert_eq!(storage.latest_local_clipboard_copy(local).unwrap(), Some(private.created_hlc));
        let copy = make_file_record(local, "team.txt", b"team", false, now + 1, 0, None);
        assert!(matches!(storage.insert_or_merge_paste(&copy, &[], true).unwrap(), InsertOutcome::Inserted(_)));
        drop(storage);
        let reopened = Storage::open(&db, &[12; 32]).unwrap();
        assert_eq!(reopened.latest_local_clipboard_copy(local).unwrap(), Some(copy.created_hlc));
    }

    #[test]
    fn file_capture_dedup_suppresses_bursts_and_preserves_intentional_recopy_and_distinct_manifests()
    {
        let sender = Storage::open_in_memory(&[11; 32]).unwrap();
        let receiver = Storage::open_in_memory(&[12; 32]).unwrap();
        let circle = replication_circle(&sender);
        replication_circle(&receiver);
        let origin = DeviceId([1; 16]);
        let peer = DeviceId([2; 16]);

        let readme_v1 = b"# Synthetic README\nline 1\n";
        let first = make_file_record(
            origin,
            "README.md",
            readme_v1,
            false,
            10_000,
            0,
            Some("explorer"),
        );
        let outcome1 = sender
            .insert_paste_with_offers(&first, &[], true, SharingScope::Circle, &[peer], None)
            .unwrap();
        assert!(matches!(outcome1, InsertOutcome::Inserted(ref r) if r.id == first.id));

        let offer1 = sender
            .claim_live_offer(
                circle,
                peer,
                PlatformKind::MacOs,
                first.id,
                now_unix_ms() as i64,
            )
            .unwrap()
            .expect("initial file live offer");
        let (rx_ev1, digest1) = receiver
            .accept_replica(&offer1.state, Some(origin))
            .unwrap();
        assert!(matches!(rx_ev1, Some((ref r, true)) if r.id == first.id));
        sender
            .finish_live_offer(peer, first.id, &offer1.capture_id, digest1)
            .unwrap();

        // 1. Immediate duplicate burst (Explorer OLE re-render / parallel manual capture with different source metadata)
        let burst = make_file_record(origin, "README.md", readme_v1, false, 10_150, 1, None);
        let burst_outcome = sender
            .insert_paste_with_offers(&burst, &[], true, SharingScope::Circle, &[peer], None)
            .unwrap();
        assert_eq!(burst_outcome, InsertOutcome::SuppressedDuplicateFile);
        assert_eq!(sender.all_visible_items().unwrap().len(), 1);
        assert!(
            sender
                .due_live_offers(circle, peer, now_unix_ms() as i64, 8)
                .unwrap()
                .is_empty(),
            "suppressed burst must not enqueue a redundant live offer"
        );

        // 2. Identical bytes under a DIFFERENT filename must NOT collide with README.md
        let notes = make_file_record(
            origin,
            "NOTES.md",
            readme_v1,
            false,
            10_200,
            2,
            Some("explorer"),
        );
        assert!(matches!(
            sender
                .insert_paste_with_offers(&notes, &[], true, SharingScope::Circle, &[peer], None)
                .unwrap(),
            InsertOutcome::Inserted(ref r) if r.id == notes.id
        ));
        assert_eq!(sender.all_visible_items().unwrap().len(), 2);

        // 3. Two distinct empty directories both have zero hash and must NOT collide
        let dir_a = make_file_record(origin, "alpha", b"", true, 10_210, 3, Some("Finder"));
        let dir_b = make_file_record(origin, "beta", b"", true, 10_220, 4, Some("Finder"));
        assert!(matches!(
            sender
                .insert_scoped_paste(&dir_a, &[], true, SharingScope::Circle)
                .unwrap(),
            InsertOutcome::Inserted(_)
        ));
        assert!(matches!(
            sender
                .insert_scoped_paste(&dir_b, &[], true, SharingScope::Circle)
                .unwrap(),
            InsertOutcome::Inserted(_)
        ));
        assert_eq!(sender.all_visible_items().unwrap().len(), 4);

        // 4. Intentional recopy of README.md after other captures (even within 5s) promotes the single row
        //    and sends a fresh live offer to peers without creating a duplicate row.
        let recopy_after_other = make_file_record(
            origin,
            "README.md",
            readme_v1,
            false,
            10_300,
            5,
            Some("explorer"),
        );
        let promoted = sender
            .insert_paste_with_offers(
                &recopy_after_other,
                &[],
                true,
                SharingScope::Circle,
                &[peer],
                None,
            )
            .unwrap();
        assert!(matches!(promoted, InsertOutcome::PromotedExisting(ref r) if r.id == first.id));
        assert_eq!(sender.all_visible_items().unwrap().len(), 4);
        let offer2 = sender
            .claim_live_offer(
                circle,
                peer,
                PlatformKind::MacOs,
                first.id,
                now_unix_ms() as i64,
            )
            .unwrap()
            .expect("intentional recopy must emit a fresh live offer");
        assert_ne!(offer2.capture_id, offer1.capture_id);
        let (rx_ev2, digest2) = receiver
            .accept_replica(&offer2.state, Some(origin))
            .unwrap();
        assert!(matches!(rx_ev2, Some((ref r, true)) if r.id == first.id));
        assert_eq!(receiver.all_visible_items().unwrap().len(), 1);
        sender
            .finish_live_offer(peer, first.id, &offer2.capture_id, digest2)
            .unwrap();

        // 5. Intentional recopy after the 5s burst window (with nothing in between) promotes cleanly
        let recopy_later = make_file_record(
            origin,
            "README.md",
            readme_v1,
            false,
            20_000,
            6,
            Some("explorer"),
        );
        assert!(matches!(
            sender
                .insert_paste_with_offers(
                    &recopy_later,
                    &[],
                    true,
                    SharingScope::Circle,
                    &[peer],
                    None,
                )
                .unwrap(),
            InsertOutcome::PromotedExisting(ref r) if r.id == first.id
        ));
        assert_eq!(sender.all_visible_items().unwrap().len(), 4);

        // 6. Edited README.md content (different BLAKE3 hash) inserts a new row immediately
        let readme_v2 = b"# Synthetic README\nline 1\nline 2 edited\n";
        let edited = make_file_record(
            origin,
            "README.md",
            readme_v2,
            false,
            20_100,
            7,
            Some("explorer"),
        );
        assert!(matches!(
            sender
                .insert_scoped_paste(&edited, &[], true, SharingScope::Circle)
                .unwrap(),
            InsertOutcome::Inserted(ref r) if r.id == edited.id
        ));
        assert_eq!(sender.all_visible_items().unwrap().len(), 5);

        // 7. Deleting edited README.md then re-copying immediately inserts a fresh row
        sender
            .apply_mutation(
                &PasteMutation::Delete {
                    item_id: edited.id,
                    hlc: HlcTimestamp::new(20_150, 8, origin),
                },
                false,
            )
            .unwrap();
        let reborn = make_file_record(
            origin,
            "README.md",
            readme_v2,
            false,
            20_200,
            9,
            Some("explorer"),
        );
        assert!(matches!(
            sender
                .insert_scoped_paste(&reborn, &[], true, SharingScope::Circle)
                .unwrap(),
            InsertOutcome::Inserted(ref r) if r.id == reborn.id
        ));
    }

    #[test]
    fn fts5_search_matches_urls_domains_ips_emails_versions_and_hyphens() {
        let dir = tempdir().unwrap();
        let storage = Storage::open(dir.path().join("fts.db"), &[0x42u8; 32]).unwrap();
        let dev = DeviceId::from_ed25519_pub(&[9u8; 32]);

        let samples = [
            "https://github.com/prabesh-bhetwal/unisync",
            "server at 192.168.1.50 ready",
            "contact alice@example.com for access",
            "release v0.4.1 cross-device-sync build",
        ];
        for (i, text) in samples.iter().enumerate() {
            let rec = make_text_record(dev, text, 10_000 + i as u64, i as u32);
            storage
                .insert_scoped_paste(&rec, &[], true, SharingScope::Circle)
                .unwrap();
        }

        for (query, expected_substr) in [
            ("https://github.com/prabesh-bhetwal/unisync", "prabesh-bhetwal"),
            ("github.com", "github.com"),
            ("192.168.1.50", "192.168.1.50"),
            ("alice@example.com", "alice@example.com"),
            ("v0.4.1", "v0.4.1"),
            ("cross-device-sync", "cross-device-sync"),
        ] {
            let hits = storage
                .search_items(&SearchFilter {
                    query: Some(query.into()),
                    limit: 10,
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(
                hits.len(),
                1,
                "expected 1 FTS hit for query `{query}`, got {}",
                hits.len()
            );
            assert!(
                hits[0]
                    .plain_text_preview()
                    .unwrap_or_default()
                    .contains(expected_substr),
                "wrong hit for `{query}`"
            );
        }
    }

    #[test]
    fn a_new_replica_revision_can_return_after_local_eviction() {
        let storage = Storage::open_in_memory(&[1; 32]).unwrap();
        replication_circle(&storage);
        let origin = DeviceId([1; 16]);
        let now = now_unix_ms();
        let base = make_text_record(origin, "synthetic clipboard sample", now, 0);
        let id = base.id;
        let mut state = ReplicaState { scope: SharingScope::Circle, base, mutations: vec![] };
        storage.accept_replica(&state, None).unwrap();
        storage.apply_mutation(&PasteMutation::Delete {
            item_id: id, hlc: HlcTimestamp::new(now, 1, origin),
        }, true).unwrap();
        storage.run_gc(now + UNDO_GRACE_MS + 5000, u64::MAX, u64::MAX).unwrap();
        assert!(matches!(storage.accept_replica(&state, None), Err(StorageError::ReplicaEvicted)));
        state.mutations.push(PasteMutation::SetPinned {
            item_id: id, pinned: true, hlc: HlcTimestamp::new(now + 1, 0, origin),
        });
        let record = storage.accept_replica(&state, None).unwrap().0.unwrap().0;
        assert!(record.is_pinned);
        assert_eq!(record.id, id);
    }

    #[test]
    fn undo_does_not_resurrect_a_scrubbed_legacy_record() {
        let storage = Storage::open_in_memory(&[1; 32]).unwrap();
        let origin = DeviceId([1; 16]);
        let now = now_unix_ms();
        let mut record = make_text_record(origin, "legacy", now, 0);
        record.is_deleted = true;
        {
            let mut conn = storage.conn.lock().unwrap();
            let tx = conn.transaction().unwrap();
            replication::scrub_tombstone(&tx, &mut record).unwrap();
            write_paste_row(&tx, &record, &[]).unwrap();
            assert!(replica_state(&tx, record.id).unwrap().is_none());
            tx.commit().unwrap();
        }
        let restore = PasteMutation::Restore { item_id: record.id, hlc: HlcTimestamp::new(now, 1, origin) };
        assert!(!storage.undo_synced_deletion(&restore, record.updated_hlc, None).unwrap());
        assert!(storage.get_item(record.id).unwrap().unwrap().is_deleted);
    }

    #[test]
    fn mobile_undo_rejects_expired_and_purged_rows_in_the_write_transaction() {
        let storage = Storage::open_in_memory(&[1; 32]).unwrap();
        let origin = DeviceId([1; 16]);
        let now = now_unix_ms();
        for local_only in [true, false] {
            let record = make_text_record(origin, "temporary", now, 0);
            let item_id = record.id;
            let space = Some(SpaceId::Personal);
            storage.insert_paste_in_space(&record, SpaceId::Personal, false, &[], true).unwrap();
            let hlc = HlcTimestamp::new(now, 1, origin);
            let delete = PasteMutation::Delete { item_id, hlc };
            assert!(storage.delete_for_undo(&delete, local_only, false, space, now as i64).unwrap());
            let undo = || {
                if local_only {
                    storage.restore_local_deletion(item_id, Some(now as i64), space)
                } else {
                    let restore = PasteMutation::Restore { item_id, hlc: HlcTimestamp::new(now, 2, origin) };
                    storage.undo_synced_deletion(&restore, hlc, space)
                }
            };
            // Move the expiry through the cutoff without relying on a wall-clock sleep.
            storage.conn.lock().unwrap().execute(
                "UPDATE paste_items SET expires_at_ms = 1 WHERE id = ?1", [item_id.to_string()],
            ).unwrap();
            assert!(!undo().unwrap());
            storage.conn.lock().unwrap().execute(
                "DELETE FROM paste_items WHERE id = ?1", [item_id.to_string()],
            ).unwrap();
            assert!(!undo().unwrap());
        }
    }

    #[test]
    fn pinning_cannot_undo_a_delete_and_a_more_recent_copy_can_restore_it() {
        let storage = Storage::open_in_memory(&[1; 32]).unwrap();
        replication_circle(&storage);
        let origin = DeviceId([1; 16]);
        let now = now_unix_ms();
        let mut base = make_text_record(origin, "synthetic clipboard sample", now, 0);
        base.updated_hlc = HlcTimestamp::new(now + 3, 0, origin);
        let deleted = ReplicaState {
            scope: SharingScope::Circle,
            mutations: vec![
                PasteMutation::Delete { item_id: base.id, hlc: HlcTimestamp::new(now + 2, 0, origin) },
                PasteMutation::SetPinned { item_id: base.id, pinned: true, hlc: base.updated_hlc },
            ],
            base: base.clone(),
        };
        storage.accept_replica(&deleted, None).unwrap();
        assert!(storage.get_item(base.id).unwrap().unwrap().is_deleted);
        let restored = ReplicaState {
            scope: SharingScope::Circle,
            mutations: vec![PasteMutation::Restore { item_id: base.id, hlc: HlcTimestamp::new(now + 4, 0, origin) }],
            base,
        };
        storage.accept_replica(&restored, None).unwrap();
        assert!(!storage.get_item(restored.base.id).unwrap().unwrap().is_deleted);
    }

    #[test]
    fn newer_undo_recovers_content_from_a_legacy_replica_after_scrubbing() {
        let origin = DeviceId([1; 16]);
        let now = now_unix_ms();
        let base = make_text_record(origin, "original clipboard sample", now, 0);
        let delete = PasteMutation::Delete {
            item_id: base.id, hlc: HlcTimestamp::new(now, 1, origin),
        };
        let restore = PasteMutation::Restore {
            item_id: base.id, hlc: HlcTimestamp::new(now, 2, origin),
        };
        let deleted = ReplicaState { scope: SharingScope::Circle, base: base.clone(), mutations: vec![delete] };
        let undone = ReplicaState { scope: SharingScope::Circle, base: base.clone(), mutations: vec![restore.clone()] };
        let receiver = Storage::open_in_memory(&[1; 32]).unwrap();
        let circle = replication_circle(&receiver);
        let (_, delete_digest) = receiver.accept_replica(&deleted, None).unwrap();
        let peer = DeviceId([2; 16]);
        receiver.acknowledge_replica(peer, base.id, delete_digest).unwrap();
        receiver.run_gc(now + UNDO_GRACE_MS + 5000, u64::MAX, u64::MAX).unwrap();
        assert!(receiver.get_item(base.id).unwrap().unwrap().representations.is_empty());
        let scrubbed = receiver.replica_for_delivery(circle, base.id).unwrap().unwrap();
        let pending = |peer| receiver.pending_replicas(
            circle, peer, PlatformKind::Android, &ReplicaAudience::all(), "", 8,
        ).unwrap();
        assert!(pending(peer).is_empty());
        assert_eq!(pending(DeviceId([3; 16])).len(), 1);

        let restorer = Storage::open_in_memory(&[1; 32]).unwrap();
        let restorer_circle = replication_circle(&restorer);
        restorer.accept_replica(&deleted, None).unwrap();
        restorer.apply_mutation(&restore, false).unwrap();
        let local_undo = restorer.replica_for_delivery(restorer_circle, base.id).unwrap().unwrap();
        assert_eq!(local_undo.base.updated_hlc, restore.hlc());
        restorer.accept_replica(&scrubbed, None).unwrap();
        receiver.accept_replica(&undone, None).unwrap();
        for store in [&restorer, &receiver] {
            let restored = store.get_item(base.id).unwrap().unwrap();
            assert!(!restored.is_deleted);
            assert_eq!(restored.plain_text_preview(), base.plain_text_preview());
        }
    }

    #[test]
    fn restoring_clock_ignores_future_replication_cursors() {
        let storage = Storage::open_in_memory(&[1; 32]).unwrap();
        let origin = DeviceId([1; 16]);
        let local = DeviceId([2; 16]);
        let now = now_unix_ms();
        let future = now + 86_400_000;
        storage.with_conn(|conn| {
            let tx = conn.transaction()?;
            update_cursor(&tx, origin, HlcTimestamp::new(future, 1, origin))?;
            update_cursor(&tx, local, HlcTimestamp::new(now + 20_000, 9, local))?;
            tx.commit()?;
            Ok(())
        }).unwrap();
        let restored = storage.restored_clock(local).unwrap().tick();
        assert_eq!(restored.physical_ms, now + 20_000);
        assert_eq!(restored.logical, 10);
    }

    #[test]
    fn replica_applies_queued_pin_from_an_eligible_legacy_peer() {
        let storage = Storage::open_in_memory(&[1; 32]).unwrap();
        replication_circle(&storage);
        let origin = DeviceId([1; 16]);
        let now = now_unix_ms();
        for (platform, pinned) in [(PlatformKind::Windows, true), (PlatformKind::Ios, false)] {
            let base = make_text_record(origin, "synthetic clipboard sample", now, 0);
            storage.apply_legacy_remote_mutation(&PasteMutation::SetPinned {
                item_id: base.id, pinned: true, hlc: HlcTimestamp::new(now, 1, origin),
            }, platform).unwrap();
            let state = ReplicaState { scope: SharingScope::NonApple, base, mutations: vec![] };
            assert_eq!(storage.accept_replica(&state, None).unwrap().0.unwrap().0.is_pinned, pinned);
        }
    }

    #[test]
    fn skipped_downloads_wait_for_policy_changes() {
        let storage = Storage::open_in_memory(&[1; 32]).unwrap();
        let origin = DeviceId([1; 16]);
        let item = make_file_record(origin, "sample.txt", b"sample", false, now_unix_ms(), 0, None);
        storage.insert_or_merge_paste(&item, &[], false).unwrap();
        storage.queue_clipboard_download(item.id).unwrap();
        storage.defer_clipboard_download_for_policy(item.id).unwrap();
        storage.wake_clipboard_downloads().unwrap();
        assert!(storage.next_clipboard_download().unwrap().is_none());
        storage.requeue_policy_clipboard_downloads().unwrap();
        assert_eq!(storage.next_clipboard_download().unwrap(), Some((item.id, 0)));
    }

    #[test]
    fn local_media_survives_ageing_and_a_lower_storage_budget() {
        let storage = Storage::open_in_memory(&[1; 32]).unwrap();
        let origin = DeviceId([1; 16]);
        let item = make_file_record(origin, "sample.txt", b"sample", false, 10, 0, None);
        let text = make_text_record(origin, "keep", 20, 0);
        storage.insert_or_merge_paste(&item, &[], true).unwrap();
        storage.insert_or_merge_paste(&text, &[], true).unwrap();
        assert!(storage.run_gc_with_expirations(1_000, 50, 4, Some(origin)).unwrap().orphaned.is_empty());
        assert!(storage.get_item(item.id).unwrap().is_some());
        assert!(storage.get_item(text.id).unwrap().is_some());
        let mut pinned = make_file_record(origin, "pinned.txt", b"pin", false, 11, 0, None);
        pinned.is_pinned = true;
        let mut tagged = make_file_record(origin, "tagged.txt", b"tag", false, 12, 0, None);
        tagged.tags.push("keep".into());
        let offline = make_file_record(origin, "offline.txt", b"off", false, 13, 0, None);
        let current = make_file_record(origin, "current.txt", b"now", false, 14, 0, None);
        let deleted = make_file_record(origin, "deleted.txt", b"deleted", false, 15, 0, None);
        for protected in [&pinned, &tagged, &offline, &current, &deleted] {
            storage.insert_or_merge_paste(protected, &[], true).unwrap();
        }
        storage.finish_clipboard_download(offline.id, true, 3).unwrap();
        storage.note_current_clipboard(current.id);
        storage.apply_mutation(&PasteMutation::Delete {
            item_id: deleted.id, hlc: HlcTimestamp::new(30, 0, origin),
        }, false).unwrap();
        storage.set_media_capture_budget(18);
        let next = make_file_record(origin, "next.txt", b"next", false, 1_100, 0, None);
        storage.insert_or_merge_paste(&next, &[], true).unwrap();
        assert!(storage.get_item(item.id).unwrap().is_none());
        assert!(storage.get_item(next.id).unwrap().is_some());
        assert!(storage.get_item(text.id).unwrap().is_some());
        for protected in [&pinned, &tagged, &offline, &current] {
            assert!(storage.get_item(protected.id).unwrap().is_some());
        }
    }

    #[test]
    fn media_copy_time_controls_remote_ttl_after_metadata_undo_and_recopy() {
        let storage = Storage::open_in_memory(&[1; 32]).unwrap();
        let origin = DeviceId([1; 16]);
        let local = DeviceId([2; 16]);
        let now = now_unix_ms();
        let aged = make_file_record(origin, "aged.bin", b"aged", false, now - 200_000, 0, None);
        let recopied = make_file_record(origin, "recopied.bin", b"recopied", false, now - 200_000, 0, None);
        for record in [&aged, &recopied] {
            storage.insert_or_merge_paste(record, &[], true).unwrap();
        }
        let stamp = |offset: u64| HlcTimestamp::new(now - offset, 0, origin);
        for (pinned, offset) in [(true, 400), (false, 300)] {
            assert!(storage.apply_mutation(&PasteMutation::SetPinned {
                item_id: aged.id, pinned, hlc: stamp(offset),
            }, false).unwrap());
        }
        assert!(storage.set_clipboard_description(aged.id, aged.content_hash, Some("older file")).unwrap());
        assert!(storage.apply_mutation(&PasteMutation::Delete {
            item_id: aged.id, hlc: stamp(200),
        }, false).unwrap());
        let promoted = storage.promote_item(recopied.id, stamp(150)).unwrap().unwrap();
        assert_eq!(promoted.last_copied_hlc(), stamp(150));
        let grace = storage.run_gc_with_expirations(now, 1_000, u64::MAX, Some(local)).unwrap();
        assert!(grace.orphaned.is_empty());
        let deleted = storage.get_item(aged.id).unwrap().unwrap();
        assert!(deleted.is_deleted);
        assert_eq!(deleted.representations, aged.representations);
        assert!(storage.apply_mutation(&PasteMutation::Restore {
            item_id: aged.id, hlc: stamp(100),
        }, false).unwrap());
        let outcome = storage.run_gc_with_expirations(now, 1_000, u64::MAX, Some(local)).unwrap();
        assert_eq!(outcome.orphaned, vec![aged.content_hash]);
        assert!(outcome.expired.is_empty());
        assert!(storage.get_item(aged.id).unwrap().is_none());
        assert!(storage.get_item(recopied.id).unwrap().is_some());
    }

    #[test]
    fn media_copy_time_controls_storage_trim_and_breaks_ties() {
        let storage = Storage::open_in_memory(&[1; 32]).unwrap();
        let origin = DeviceId([1; 16]);
        let local = DeviceId([2; 16]);
        let file = |name, bytes: &[u8], id, millis, logical| {
            let mut record = make_file_record(origin, name, bytes, false, millis, logical, None);
            record.id = Uuid::from_u128(id);
            record
        };
        let oldest = file("first.bin", b"aaaa", 2, 100, 0);
        let tied = file("second.bin", b"bbbb", 3, 100, 0);
        let logical_next = file("third.bin", b"cccc", 1, 100, 1);
        let recopied = file("recopied.bin", b"dddd", 4, 50, 0);
        for record in [&tied, &logical_next, &oldest, &recopied] {
            storage.insert_or_merge_paste(record, &[], true).unwrap();
        }
        assert!(storage.promote_item(recopied.id, HlcTimestamp::new(200, 0, origin)).unwrap().is_some());
        for (pinned, millis) in [(true, 300), (false, 400)] {
            assert!(storage.apply_mutation(&PasteMutation::SetPinned {
                item_id: oldest.id, pinned, hlc: HlcTimestamp::new(millis, 0, origin),
            }, false).unwrap());
        }

        // One 4-byte eviction reduces 16 bytes to the trim target of 80% of 15.
        let first = storage.run_gc_with_expirations(500, u64::MAX, 15, Some(local)).unwrap();
        assert_eq!(first.orphaned, vec![oldest.content_hash]);
        assert!(storage.get_item(oldest.id).unwrap().is_none());
        let second = storage.run_gc_with_expirations(500, u64::MAX, 10, Some(local)).unwrap();
        assert_eq!(second.orphaned, vec![tied.content_hash]);
        assert!(storage.get_item(tied.id).unwrap().is_none());
        assert!(storage.get_item(logical_next.id).unwrap().is_some());
        assert!(storage.get_item(recopied.id).unwrap().is_some());
    }

    #[test]
    fn media_copy_time_controls_capture_admission_after_undo_and_recopy() {
        let storage = Arc::new(Storage::open_in_memory(&[1; 32]).unwrap());
        let origin = DeviceId([1; 16]);
        let recopied = make_file_record(origin, "recopied.bin", b"copy", false, 100, 0, None);
        let undone = make_file_record(origin, "undone.bin", b"undo", false, 200, 0, None);
        let current = make_file_record(origin, "current.bin", b"keep", false, 300, 0, None);
        for record in [&recopied, &undone, &current] {
            storage.insert_or_merge_paste(record, &[], true).unwrap();
        }
        let stamp = |millis| HlcTimestamp::new(millis, 0, origin);
        assert!(storage.promote_item(recopied.id, stamp(400)).unwrap().is_some());
        storage.note_current_clipboard(current.id);
        assert!(storage.apply_mutation(&PasteMutation::Delete {
            item_id: undone.id, hlc: stamp(500),
        }, false).unwrap());
        assert!(storage.apply_mutation(&PasteMutation::Restore {
            item_id: undone.id, hlc: stamp(600),
        }, false).unwrap());
        assert!(storage.set_clipboard_description(undone.id, undone.content_hash, Some("restored file")).unwrap());
        storage.set_media_capture_budget(12);
        let next = make_file_record(origin, "next.bin", b"next", false, 700, 0, None);

        // With both eligible items being read there is no safe eviction.
        let reading_recopy = storage.protect_clipboard_read(ClipboardReadTarget::Item(recopied.id));
        let reading_undo = storage.protect_clipboard_read(ClipboardReadTarget::Blob(undone.content_hash));
        assert!(storage.insert_or_merge_paste(&next, &[], true).is_err());
        drop((reading_recopy, reading_undo));
        storage.insert_or_merge_paste(&next, &[], true).unwrap();
        assert!(storage.get_item(undone.id).unwrap().is_none());
        for kept in [&recopied, &current, &next] {
            assert!(storage.get_item(kept.id).unwrap().is_some());
        }
    }

    #[test]
    fn schedule_uses_the_weekday_after_the_time_zone_offset() {
        let storage = Storage::open_in_memory(&[1; 32]).unwrap();
        assert_eq!(storage.schedule_time(23 * 3_600_000, "+10:00").unwrap(), Some((4, 9 * 60)));
    }

    #[test]
    fn migration_preserves_search_rows_from_unversioned_database() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("storage/v0_12_3_schema.sql")).unwrap();
        let origin = DeviceId([1; 16]);
        let record = make_text_record(origin, "input -> output", now_unix_ms(), 0);
        let id = record.id;
        legacy_write_text(&conn, &record);
        let storage = Storage::init_schema(conn).unwrap();
        let downgraded = make_text_record(origin, "legacy downgrade write", now_unix_ms(), 1);
        storage.with_conn(|conn| {
            let mut edited = record.clone();
            edited.ocr_text = Some("legacy OCR edit".into());
            let mut bytes = Vec::new();
            ciborium::into_writer(&edited, &mut bytes).unwrap();
            // Legacy SQLite writers update record_cbor without writing smart_lens.
            conn.execute("UPDATE paste_items SET record_cbor = ?2 WHERE id = ?1", params![id.to_string(), bytes])?;
            let lens: Option<String> = conn.query_row(
                "SELECT smart_lens FROM paste_items WHERE id = ?1", [id.to_string()], |row| row.get(0),
            )?;
            assert_eq!(lens, None);
            legacy_write_text(conn, &downgraded);
            Ok(())
        }).unwrap();
        let storage = Storage::init_schema(storage.conn.into_inner().unwrap()).unwrap();
        storage.with_conn(|conn| {
            let lens: String = conn.query_row(
                "SELECT smart_lens FROM paste_items WHERE id = ?1", [id.to_string()], |row| row.get(0),
            )?;
            let current: Vec<u8> = conn.query_row(
                "SELECT record_cbor FROM paste_items WHERE id = ?1", [id.to_string()], |row| row.get(0),
            )?;
            let record: PasteRecord = ciborium::from_reader(current.as_slice()).unwrap();
            assert_eq!(lens, crate::smart::classify_smart_lens(&record).as_str());
            Ok(())
        }).unwrap();
        let exact = storage.search_items(&SearchFilter { query: Some("->".into()), limit: 20, ..Default::default() }).unwrap();
        assert_eq!(exact.iter().map(|record| record.id).collect::<Vec<_>>(), vec![id]);
        let result = storage.search_items(&SearchFilter { query: Some("output".into()), limit: 20, ..Default::default() }).unwrap();
        assert_eq!(result.len(), 1);
        let downgrade_search = storage.search_items(&SearchFilter { query: Some("downgrade".into()), limit: 20, ..Default::default() }).unwrap();
        assert_eq!(downgrade_search[0].id, downgraded.id);
        let concurrent = make_text_record(origin, "legacy concurrent write", now_unix_ms(), 2);
        storage.with_conn(|conn| {
            legacy_write_text(conn, &concurrent);
            Ok(())
        }).unwrap();
        let fresh = make_text_record(origin, "new capture after legacy insert", now_unix_ms(), 3);
        storage.insert_or_merge_paste(&fresh, &[], true).unwrap();
        assert!(storage.get_item(fresh.id).unwrap().is_some());
        storage.with_conn(|conn| { conn.pragma_update(None, "user_version", 2)?; Ok(()) }).unwrap();
        assert!(Storage::init_schema(storage.conn.into_inner().unwrap()).is_err());
    }

    fn legacy_write_text(conn: &Connection, record: &PasteRecord) {
        let mut bytes = Vec::new();
        ciborium::into_writer(record, &mut bytes).unwrap();
        conn.execute(
            "INSERT INTO paste_items (id, origin_device_id, created_phys_ms, created_logical, created_node_id,
              updated_phys_ms, updated_logical, updated_node_id, primary_type, content_hash, is_pinned, is_deleted,
              total_size_bytes, record_cbor)
             VALUES (?1, ?2, ?3, 0, ?2, ?3, 0, ?2, ?4, ?5, 0, 0, ?6, ?7)",
            params![record.id.to_string(), record.origin_device_id.to_hex(),
                record.created_hlc.physical_ms as i64, record.primary_type.as_u8(),
                record.content_hash.as_slice(), record.total_size_bytes as i64, bytes],
        ).unwrap();
        conn.execute(
            "INSERT INTO paste_fts (item_id, search_text, tags_text, source_app) VALUES (?1, ?2, '', '')",
            params![record.id.to_string(), record.plain_text_preview().unwrap()],
        ).unwrap();
    }

    #[test]
    fn gc_honors_undo_grace_strips_tombstones_evicts_local_only_deleted_and_blocks_resurrection() {
        let dir = tempdir().unwrap();
        let storage = Storage::open(dir.path().join("gc.db"), &[0x55u8; 32]).unwrap();
        let identity = crate::crypto::DeviceIdentity::generate();
        let peer_id = crate::crypto::DeviceIdentity::generate();
        let make_prof = |id: &crate::crypto::DeviceIdentity| DeviceProfile {
            device_id: id.device_id(),
            device_name: "Node".into(),
            platform: PlatformKind::Linux,
            os_version: String::new(),
            app_version: String::new(),
            ed25519_pub: id.ed25519_public_bytes(),
            x25519_pub: id.x25519_public_bytes(),
            iroh_node_id: None,
            endpoints: Vec::new(),
            allowed_spaces: unisync_protocol::SPACE_MASK_DUAL,
        };
        let mut membership =
            crate::circle::CircleManager::create(&identity, make_prof(&identity)).unwrap();
        membership
            .add_member(&identity, make_prof(&peer_id))
            .unwrap();
        storage.save_circle_snapshot(membership.snapshot()).unwrap();
        let origin = identity.device_id();
        let peer = peer_id.device_id();
        let base_ms = now_unix_ms();

        // Circle-deleted image + synced/pinned locally-deleted file.
        let img_hash = [0xAAu8; 32];
        let img = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: origin,
            created_hlc: HlcTimestamp::new(base_ms, 1, origin),
            updated_hlc: HlcTimestamp::new(base_ms, 1, origin),
            copied_hlc: None,
            primary_type: PasteType::Image,
            content_hash: img_hash,
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Image,
                mime_type: "image/png".into(),
                inline_data: None,
                blob_ref: Some(BlobRef {
                    blob_hash: img_hash,
                    total_size_bytes: 4096,
                    image_width: Some(10),
                    image_height: Some(10),
                    thumbnail_bytes: None,
                    file_name: Some("snap.png".into()),
                    file_manifest: Vec::new(),
                }),
                size_bytes: 4096,
            }],
            source_app_id: None,
            source_app_name: None,
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: vec![],
            ocr_text: None,
            url_title: None,
            total_size_bytes: 4096,
            expires_at_ms: None,
            relay_seen: Vec::new(),
            otp_info: None,
        };
        storage
            .insert_scoped_paste(&img, &[], true, SharingScope::Circle)
            .unwrap();

        let file_rec = make_file_record(
            origin,
            "kept.pdf",
            b"secret-pdf-bytes",
            false,
            base_ms + 10,
            2,
            None,
        );
        let file_hash = file_rec.representations[0]
            .blob_ref
            .as_ref()
            .unwrap()
            .blob_hash;
        storage
            .insert_scoped_paste(&file_rec, &[], true, SharingScope::Circle)
            .unwrap();
        // Pin & mark kept_offline to prove local_only_deleted STILL evicts past grace!
        storage
            .apply_mutation(
                &PasteMutation::SetPinned {
                    item_id: file_rec.id,
                    pinned: true,
                    hlc: HlcTimestamp::new(base_ms + 20, 3, origin),
                },
                false,
            )
            .unwrap();
        storage
            .finish_clipboard_download(file_rec.id, true, 16)
            .unwrap();

        // Delete img circle-wide and file_rec locally.
        let del_time = now_unix_ms() + 50;
        storage
            .apply_mutation(
                &PasteMutation::Delete {
                    item_id: img.id,
                    hlc: HlcTimestamp::new(del_time, 4, origin),
                },
                false,
            )
            .unwrap();
        storage
            .apply_mutation(
                &PasteMutation::Delete {
                    item_id: file_rec.id,
                    hlc: HlcTimestamp::new(del_time, 5, origin),
                },
                true,
            )
            .unwrap();

        // Inside 120s Undo grace window: GC MUST NOT strip or free blobs!
        let within_grace = storage
            .run_gc(del_time + 60_000, 7 * 86_400_000, 2 * 1024 * 1024 * 1024)
            .unwrap();
        assert!(within_grace.is_empty(), "blobs must survive within undo grace");

        // Past 120s Undo grace window: BOTH blobs are returned as orphaned!
        let past_grace = storage
            .run_gc(del_time + 130_000, 7 * 86_400_000, 2 * 1024 * 1024 * 1024)
            .unwrap();
        assert!(past_grace.contains(&img_hash), "circle tombstone blob must be freed");
        assert!(
            past_grace.contains(&file_hash),
            "local_only_deleted pinned blob must be freed"
        );

        // Circle tombstone row remains (with stripped payload) for peer catch-up,
        // while local_only_deleted row was evicted and recorded in replica_evictions.
        let tombstone = storage.get_item(img.id).unwrap().expect("tombstone kept");
        assert!(tombstone.is_deleted);
        assert!(tombstone.representations.is_empty());
        assert_eq!(tombstone.total_size_bytes, 0);
        let state = storage.replica_for_delivery(membership.circle_id(), img.id).unwrap().unwrap();
        assert!(state.base.representations.is_empty());
        assert_eq!(state.base.content_hash, [0; 32]);
        assert!(storage.get_item(file_rec.id).unwrap().is_none());

        // Re-receiving the evicted local_only_deleted item via accept_replica MUST NOT resurrect it or FTS-index it.
        let mut remote_with_evicted_id = make_text_record(peer, "zombie-secret-text", base_ms + 10, 2);
        remote_with_evicted_id.id = file_rec.id;
        let remote_replica = ReplicaState {
            scope: SharingScope::Circle,
            base: remote_with_evicted_id,
            mutations: Vec::new(),
        };
        assert!(matches!(storage.accept_replica(&remote_replica, Some(peer)), Err(StorageError::ReplicaEvicted)));
        let fts_hits = storage
            .search_items(&SearchFilter {
                query: Some("zombie".into()),
                limit: 10,
                ..Default::default()
            })
            .unwrap();
        assert!(fts_hits.is_empty(), "evicted item must not be indexed in FTS5");
    }

    #[test]
    fn corrupt_durable_task_row_is_quarantined_and_edit_text_reclassifies_type() {
        let dir = tempdir().unwrap();
        let storage = Storage::open(dir.path().join("tasks.db"), &[0x77u8; 32]).unwrap();
        let dev = DeviceId::from_ed25519_pub(&[3u8; 32]);

        // Inject a corrupt CBOR row ahead of a valid durable task.
        {
            let conn = storage.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO durable_tasks (status, payload_cbor, attempts, next_run_at_ms, created_at_ms, updated_at_ms)
                 VALUES ('PENDING', X'FFFF00', 0, 100, 100, 100)",
                [],
            )
            .unwrap();
        }
        let valid_id = storage.enqueue_task(&TaskKind::BlobGc, 200).unwrap();
        let claimed = storage.claim_due_tasks(500, 10).unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].id, valid_id);
        assert!(matches!(claimed[0].kind, TaskKind::BlobGc));

        // EditText reclassifies plain text -> Url -> Color cleanly.
        let rec = make_text_record(dev, "just a note", 1000, 1);
        storage
            .insert_scoped_paste(&rec, &[], true, SharingScope::Circle)
            .unwrap();
        storage
            .apply_mutation(
                &PasteMutation::EditText {
                    item_id: rec.id,
                    new_text: "https://unisync.app/docs".into(),
                    new_html: None,
                    hlc: HlcTimestamp::new(1010, 2, dev),
                },
                false,
            )
            .unwrap();
        let edited_url = storage.get_item(rec.id).unwrap().unwrap();
        assert_eq!(edited_url.primary_type, PasteType::Url);

        storage
            .apply_mutation(
                &PasteMutation::EditText {
                    item_id: rec.id,
                    new_text: "#3366ff".into(),
                    new_html: None,
                    hlc: HlcTimestamp::new(1020, 3, dev),
                },
                false,
            )
            .unwrap();
        let edited_color = storage.get_item(rec.id).unwrap().unwrap();
        assert_eq!(edited_color.primary_type, PasteType::Color);
        assert!(edited_color.color_info.is_some());
    }

    #[test]
    fn promote_item_moves_older_clip_to_top_without_duplication_and_preserves_metadata() {
        let dir = tempdir().unwrap();
        let storage = Storage::open(dir.path().join("promote.db"), &[0x88u8; 32]).unwrap();
        let mac = DeviceId::from_ed25519_pub(&[11u8; 32]);
        let android = DeviceId::from_ed25519_pub(&[22u8; 32]);

        let now = now_unix_ms();
        let yesterday = now.saturating_sub(24 * 60 * 60 * 1000);

        // 1. Yesterday unpinned text clip with tags + edit
        let old_text = make_text_record(mac, "yesterday draft", yesterday, 1);
        storage
            .insert_scoped_paste(&old_text, &[], true, SharingScope::Circle)
            .unwrap();
        storage
            .apply_mutation(
                &PasteMutation::SetTags {
                    item_id: old_text.id,
                    tags: vec!["work".into(), "urgent".into()],
                    hlc: HlcTimestamp::new(yesterday + 100, 2, mac),
                },
                false,
            )
            .unwrap();
        storage
            .apply_mutation(
                &PasteMutation::EditText {
                    item_id: old_text.id,
                    new_text: "yesterday edited".into(),
                    new_html: None,
                    hlc: HlcTimestamp::new(yesterday + 200, 3, mac),
                },
                false,
            )
            .unwrap();

        // 2. Yesterday pinned file clip with local ref + kept_offline
        let old_pinned_file = make_file_record(
            mac,
            "spec.pdf",
            b"pdf-payload",
            false,
            yesterday + 300,
            4,
            Some("Finder"),
        );
        let ref_path = dir.path().join("spec.pdf");
        std::fs::write(&ref_path, b"pdf-payload").unwrap();
        storage
            .insert_scoped_paste(&old_pinned_file, &[(0, ref_path.clone())], true, SharingScope::Circle)
            .unwrap();
        storage
            .apply_mutation(
                &PasteMutation::SetPinned {
                    item_id: old_pinned_file.id,
                    pinned: true,
                    hlc: HlcTimestamp::new(yesterday + 400, 5, mac),
                },
                false,
            )
            .unwrap();
        storage.finish_clipboard_download(old_pinned_file.id, true, 11).unwrap();

        // 3. Today's newer pinned and unpinned clips
        let newer_pinned = make_text_record(mac, "today pinned", now - 5_000, 6);
        storage
            .insert_scoped_paste(&newer_pinned, &[], true, SharingScope::Circle)
            .unwrap();
        storage
            .apply_mutation(
                &PasteMutation::SetPinned {
                    item_id: newer_pinned.id,
                    pinned: true,
                    hlc: HlcTimestamp::new(now - 4_000, 7, mac),
                },
                false,
            )
            .unwrap();

        let today_text = make_text_record(mac, "today fresh", now - 1_000, 8);
        storage
            .insert_scoped_paste(&today_text, &[], true, SharingScope::Circle)
            .unwrap();

        // Verify initial ordering: [newer_pinned, old_pinned_file, today_text, old_text]
        let before = storage.all_visible_items().unwrap();
        assert_eq!(before.len(), 4);
        assert_eq!(
            before.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![newer_pinned.id, old_pinned_file.id, today_text.id, old_text.id]
        );

        // Promote yesterday's unpinned clip from another acting device (android)
        let promoted = storage
            .promote_item(old_text.id, HlcTimestamp::new(now + 100, 1, android))
            .unwrap()
            .expect("old_text promoted");
        assert_eq!(promoted.id, old_text.id);
        assert_eq!(promoted.origin_device_id, mac);
        assert_eq!(promoted.created_hlc, old_text.created_hlc);
        assert_eq!(promoted.updated_hlc, HlcTimestamp::new(now + 100, 1, android));
        assert_eq!(promoted.tags, vec!["work".to_string(), "urgent".to_string()]);
        assert_eq!(promoted.plain_text_preview().as_deref(), Some("yesterday edited"));

        let after_unpinned = storage.all_visible_items().unwrap();
        assert_eq!(after_unpinned.len(), 4, "promotion must never duplicate rows");
        assert_eq!(
            after_unpinned.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![newer_pinned.id, old_pinned_file.id, old_text.id, today_text.id]
        );

        // Promote yesterday's pinned file clip -> moves to index 0 among pinned items while keeping pin + kept_offline + local ref!
        let promoted_file = storage
            .promote_item(old_pinned_file.id, HlcTimestamp::new(now + 200, 2, android))
            .unwrap()
            .expect("old_pinned_file promoted");
        assert!(promoted_file.is_pinned);
        assert_eq!(promoted_file.created_hlc, old_pinned_file.created_hlc);
        assert!(storage.is_clipboard_download_kept(old_pinned_file.id).unwrap());
        let file_hash = old_pinned_file.representations[0]
            .blob_ref
            .as_ref()
            .unwrap()
            .blob_hash;
        assert_eq!(storage.find_local_ref_path(&file_hash).unwrap(), Some(ref_path));

        let after_pinned = storage.all_visible_items().unwrap();
        assert_eq!(after_pinned.len(), 4);
        assert_eq!(
            after_pinned.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![old_pinned_file.id, newer_pinned.id, old_text.id, today_text.id]
        );

        // Deleted items cannot be promoted or resurrected.
        storage
            .apply_mutation(
                &PasteMutation::Delete {
                    item_id: today_text.id,
                    hlc: HlcTimestamp::new(now + 300, 3, mac),
                },
                false,
            )
            .unwrap();
        assert!(storage
            .promote_item(today_text.id, HlcTimestamp::new(now + 400, 4, mac))
            .unwrap()
            .is_none());
    }

    #[test]
    fn quick_shelf_covering_indexes_activity_summary_hit_counts_and_cd14_otp_slot1() {
        let storage = Storage::open_in_memory(&[0x61; 32]).unwrap();
        let dev_a = DeviceId([0xAA; 16]);
        let dev_b = DeviceId([0xBB; 16]);
        let now = now_unix_ms();

        // Insert Personal & Work items across two devices + an older pinned clip + an active OTP
        let mut old_pinned = make_text_record(dev_a, "old pinned template alpha", now - 50_000, 1);
        old_pinned.is_pinned = true;
        storage
            .insert_paste_in_space(&old_pinned, SpaceId::Personal, false, &[], true)
            .unwrap();

        let mut active_otp = make_text_record(dev_a, "482910", now - 30_000, 2);
        active_otp.expires_at_ms = Some(now + 300_000);
        active_otp.otp_info = Some(unisync_protocol::OtpInfo {
            code: "482910".into(),
            normalized_code: "482910".into(),
            service_name: Some("GitHub".into()),
            domain_hint: Some("github.com".into()),
            channel: unisync_protocol::OtpChannel::Sms,
            sender_label: Some("GitHub".into()),
            confidence: 95,
            consumed_at_ms: None,
            badge_expires_at_ms: None,
        });
        storage
            .insert_paste_in_space(&active_otp, SpaceId::Personal, false, &[], true)
            .unwrap();

        let fresh_a = make_text_record(dev_a, "fresh personal note alpha", now - 5_000, 3);
        assert_eq!(crate::smart::classify_smart_lens(&fresh_a), SmartLens::Notes);
        storage
            .insert_paste_in_space(&fresh_a, SpaceId::Personal, false, &[], true)
            .unwrap();

        let work_b = make_text_record(dev_b, "work architecture doc alpha", now - 2_000, 4);
        storage
            .insert_paste_in_space(&work_b, SpaceId::Work, false, &[], true)
            .unwrap();

        // 1. EXPLAIN QUERY PLAN asserts covering/partial index usage with ZERO temp B-tree sort!
        let plan_chrono = storage
            .explain_search_query_plan(
                &SearchFilter::default().with_sort_order(SortOrder::ChronologicalOnly),
            )
            .unwrap();
        let plan_chrono_joined = plan_chrono.join(" | ");
        assert!(
            plan_chrono_joined.contains("idx_paste_active_chrono"),
            "expected idx_paste_active_chrono, got: {plan_chrono_joined}"
        );
        assert!(
            !plan_chrono_joined.contains("TEMP B-TREE"),
            "unexpected TEMP B-TREE in chrono plan: {plan_chrono_joined}"
        );

        let plan_space_origin = storage
            .explain_search_query_plan(
                &SearchFilter::default()
                    .with_space(SpaceId::Work)
                    .with_origin_device(dev_b)
                    .with_sort_order(SortOrder::ChronologicalOnly),
            )
            .unwrap();
        let plan_so_joined = plan_space_origin.join(" | ");
        assert!(
            plan_so_joined.contains("idx_paste_active_by_space_origin"),
            "expected idx_paste_active_by_space_origin, got: {plan_so_joined}"
        );
        assert!(
            !plan_so_joined.contains("TEMP B-TREE"),
            "unexpected TEMP B-TREE in space+origin plan: {plan_so_joined}"
        );

        let plan_origin = storage
            .explain_search_query_plan(
                &SearchFilter::default()
                    .with_origin_device(dev_a)
                    .with_sort_order(SortOrder::ChronologicalOnly),
            )
            .unwrap();
        let plan_o_joined = plan_origin.join(" | ");
        assert!(
            plan_o_joined.contains("idx_paste_active_by_origin"),
            "expected idx_paste_active_by_origin, got: {plan_o_joined}"
        );
        assert!(
            !plan_o_joined.contains("TEMP B-TREE"),
            "unexpected TEMP B-TREE in origin plan: {plan_o_joined}"
        );

        // 2. CD-14 ChronologicalOnly promotes active unexpired OTP to Slot 1 without pinning old_pinned ahead of fresh_a
        let shelf_dev_a = storage
            .search_items_extended(
                &SearchFilter::default()
                    .with_space(SpaceId::Personal)
                    .with_origin_device(dev_a)
                    .with_sort_order(SortOrder::ChronologicalOnly)
                    .with_limit(10),
            )
            .unwrap();
        assert_eq!(
            shelf_dev_a.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![active_otp.id, fresh_a.id, old_pinned.id]
        );

        // Main Split PinnedFirst still places old_pinned at index 0!
        let main_split = storage.search_items(&SearchFilter::default()).unwrap();
        assert_eq!(main_split[0].id, old_pinned.id);

        // 3. Zero-CBOR device_activity_summary (global & space-scoped)
        let all_activity = storage.device_activity_summary(now, None).unwrap();
        assert_eq!(all_activity.len(), 2);
        let row_a = all_activity.iter().find(|r| r.device_id == dev_a).unwrap();
        assert_eq!(row_a.total_clips, 3);
        assert_eq!(row_a.clips_24h, 3);
        assert!(row_a.has_active_otp);
        let work_activity = storage
            .device_activity_summary(now, Some(SpaceId::Work))
            .unwrap();
        assert_eq!(work_activity.len(), 1);
        assert_eq!(work_activity[0].device_id, dev_b);
        assert_eq!(work_activity[0].total_clips, 1);

        // SQL-only filtered counts agree with what the same filter returns.
        let pinned_only = ShelfSearchFilter {
            pinned_only: true,
            ..Default::default()
        };
        let notes = ShelfSearchFilter {
            smart_lens: Some(SmartLens::Notes),
            ..Default::default()
        };
        for filter in [ShelfSearchFilter::default(), pinned_only, notes] {
            let listed = storage.search_items_page(&filter, None, true).unwrap();
            let counted = storage.search_device_counts(&filter).unwrap().unwrap();
            assert!(listed.total_count.is_some_and(|total| total > 0));
            assert_eq!(
                Some(counted.iter().map(|row| row.1).sum::<usize>()),
                listed.total_count
            );
        }

        // 4. Zero-CBOR search_device_hit_counts
        let hits = storage
            .search_device_hit_counts("alpha", Some(PasteType::Text), None, now)
            .unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0], (dev_a, 2));
        assert_eq!(hits[1], (dev_b, 1));

        let work_hits = storage
            .search_device_hit_counts("alpha", None, Some(SpaceId::Work), now)
            .unwrap();
        assert_eq!(work_hits, vec![(dev_b, 1)]);
    }

    #[test]
    fn device_tab_prefs_directory_backfill_space_rules_and_set_space_mutation() {
        let storage = Storage::open_in_memory(&[0x62; 32]).unwrap();
        let founder_id = crate::crypto::DeviceIdentity::generate();
        let peer_id = crate::crypto::DeviceIdentity::generate();
        let mk = |id: &crate::crypto::DeviceIdentity, name: &str, plat: PlatformKind| DeviceProfile {
            device_id: id.device_id(),
            device_name: name.into(),
            platform: plat,
            os_version: "1.0".into(),
            app_version: "0.7.0".into(),
            ed25519_pub: id.ed25519_public_bytes(),
            x25519_pub: id.x25519_public_bytes(),
            iroh_node_id: None,
            endpoints: vec![],
            allowed_spaces: unisync_protocol::SPACE_MASK_DUAL,
        };
        let mut circle = crate::circle::CircleManager::create(
            &founder_id,
            mk(&founder_id, "PraBookPro", PlatformKind::MacOs),
        )
        .unwrap();
        circle
            .add_member(&founder_id, mk(&peer_id, "Pixel 9 Pro", PlatformKind::Android))
            .unwrap();
        circle
            .revoke_member(&founder_id, peer_id.device_id(), "retired")
            .unwrap();
        storage.save_circle_snapshot(circle.snapshot()).unwrap();

        // Revoked device name is preserved in device_directory_cache (zero raw hex fallback!)
        let dir_entries = storage.list_device_directory().unwrap();
        assert_eq!(dir_entries.len(), 2);
        let revoked_entry = dir_entries
            .iter()
            .find(|e| e.device_id == peer_id.device_id())
            .unwrap();
        assert_eq!(revoked_entry.last_known_name, "Pixel 9 Pro");
        assert!(revoked_entry.is_revoked);
        assert!(revoked_entry.revoked_at_ms.is_some());
        assert_eq!(
            storage.resolve_device_name(peer_id.device_id(), circle.active_members()),
            "Pixel 9 Pro"
        );

        // Local alias takes top priority; color_slot > 7 is rejected
        assert!(storage
            .set_device_tab_pref(&DeviceTabPref {
                device_id: peer_id.device_id(),
                local_alias: Some("Old Phone".into()),
                color_slot: Some(8),
                is_pinned_tab: true,
                pin_order: Some(0),
                updated_at_ms: 100,
            })
            .is_err());
        storage
            .set_device_tab_pref(&DeviceTabPref {
                device_id: peer_id.device_id(),
                local_alias: Some("Old Phone".into()),
                color_slot: Some(3),
                is_pinned_tab: true,
                pin_order: Some(0),
                updated_at_ms: 100,
            })
            .unwrap();
        assert_eq!(
            storage.resolve_device_name(peer_id.device_id(), circle.active_members()),
            "Old Phone"
        );
        assert_eq!(storage.list_device_tab_prefs().unwrap().len(), 1);

        // Space routing rules CRUD & priority order
        storage
            .upsert_space_routing_rule(&SpaceRoutingRuleRow {
                rule_id: "r2".into(),
                match_kind: crate::spaces::SpaceRuleMatchKind::WifiSsid,
                pattern: "Office*".into(),
                target_space: SpaceId::Work,
                priority: 20,
                enabled: true,
            })
            .unwrap();
        storage
            .upsert_space_routing_rule(&SpaceRoutingRuleRow {
                rule_id: "r1".into(),
                match_kind: crate::spaces::SpaceRuleMatchKind::AppId,
                pattern: "com.microsoft.VSCode".into(),
                target_space: SpaceId::Work,
                priority: 5,
                enabled: true,
            })
            .unwrap();
        let rules = storage.list_space_routing_rules().unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].rule_id, "r1");
        assert!(storage.delete_space_routing_rule("r2").unwrap());
        assert_eq!(storage.list_space_routing_rules().unwrap().len(), 1);

        // Space item methods + PasteMutation::SetSpace LWW
        let rec = make_text_record(founder_id.device_id(), "move me", 10_000, 1);
        storage
            .insert_paste_in_space(&rec, SpaceId::Personal, true, &[[0x77; 32]], true)
            .unwrap();
        assert_eq!(
            storage.get_item_space(rec.id).unwrap(),
            Some((SpaceId::Personal, true))
        );
        let batch_spaces = storage.get_items_spaces(&[rec.id]).unwrap();
        assert_eq!(batch_spaces.get(&rec.id), Some(&(SpaceId::Personal, true)));

        assert!(storage
            .apply_mutation(
                &PasteMutation::SetSpace {
                    item_id: rec.id,
                    space_id: SpaceId::Work,
                    hlc: HlcTimestamp::new(20_000, 1, founder_id.device_id()),
                },
                false,
            )
            .unwrap());
        assert_eq!(
            storage.get_item_space(rec.id).unwrap(),
            Some((SpaceId::Work, false))
        );
        // Stale SetSpace HLC must NOT overwrite newer SetSpace!
        assert!(!storage
            .apply_mutation(
                &PasteMutation::SetSpace {
                    item_id: rec.id,
                    space_id: SpaceId::Personal,
                    hlc: HlcTimestamp::new(15_000, 1, founder_id.device_id()),
                },
                false,
            )
            .unwrap());
        assert_eq!(
            storage.get_item_space(rec.id).unwrap(),
            Some((SpaceId::Work, false))
        );
        assert!(storage.set_item_space(rec.id, SpaceId::Personal, true).unwrap());
        assert_eq!(
            storage.get_item_space(rec.id).unwrap(),
            Some((SpaceId::Personal, true))
        );
    }

    #[test]
    fn history_paging_cursor_stability_tie_breaking_and_mutations() {
        let storage = Storage::open_in_memory(&[0x71; 32]).unwrap();
        let dev_a = DeviceId([0x11; 16]);
        let dev_b = DeviceId([0x22; 16]);
        let now = now_unix_ms();

        // 1. Insert 6 items with two pinned items + equal (phys_ms, logical) tie across devices.
        let mut p1 = make_text_record(dev_a, "pinned-1", now - 40_000, 1);
        p1.is_pinned = true;
        p1.id = Uuid::from_u128(0x0195_0000_0000_7000_8000_0000_0000_0020);

        let mut p2 = make_text_record(dev_b, "pinned-2", now - 40_000, 1);
        p2.is_pinned = true;
        p2.id = Uuid::from_u128(0x0195_0000_0000_7000_8000_0000_0000_0010);

        let mut u1 = make_text_record(dev_a, "unpinned-1", now - 20_000, 5);
        u1.id = Uuid::from_u128(0x0195_0000_0000_7000_8000_0000_0000_0040);
        let mut u2 = make_text_record(dev_b, "unpinned-2-tie", now - 20_000, 5);
        u2.id = Uuid::from_u128(0x0195_0000_0000_7000_8000_0000_0000_0030);
        let mut u3 = make_text_record(dev_a, "unpinned-3", now - 25_000, 1);
        u3.id = Uuid::from_u128(0x0195_0000_0000_7000_8000_0000_0000_0025);
        let mut u4 = make_text_record(dev_a, "unpinned-4-to-promote", now - 30_000, 1);
        u4.id = Uuid::from_u128(0x0195_0000_0000_7000_8000_0000_0000_0015);
        let mut u5 = make_text_record(dev_b, "unpinned-5-expiring", now - 35_000, 1);
        u5.id = Uuid::from_u128(0x0195_0000_0000_7000_8000_0000_0000_0012);
        u5.expires_at_ms = Some(now + 60_000);
        let mut u6 = make_text_record(dev_a, "unpinned-6-oldest", now - 45_000, 1);
        u6.id = Uuid::from_u128(0x0195_0000_0000_7000_8000_0000_0000_0005);

        for rec in [&p2, &p1, &u2, &u1, &u3, &u4, &u5, &u6] {
            storage.insert_or_merge_paste(rec, &[], true).unwrap();
        }

        let filter = ShelfSearchFilter::default().with_limit(2);

        // Page 0: pinned tie-break p1.id > p2.id -> [p1, p2]
        let page0 = storage.search_items_page(&filter, None, true).unwrap();
        assert_eq!(page0.total_count, Some(8));
        assert!(page0.has_more);
        assert_eq!(
            page0.items.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![p1.id, p2.id]
        );
        let c0 = page0.next_cursor.expect("page0 cursor");

        // While user is scrolling to page 1:
        // - insert a brand-new pinned clip AND a brand-new unpinned clip above cursor
        // - delete p1 (already seen on page 0)
        // - promote u4 (which was on page 2) to the top of unpinned
        // - expire u5 by setting expires_at_ms in the past
        let mut live_new = make_text_record(dev_a, "live-new-clip", now + 10_000, 1);
        live_new.id = Uuid::from_u128(0x0195_0000_0000_7000_8000_0000_0000_0099);
        storage.insert_or_merge_paste(&live_new, &[], true).unwrap();

        let mut live_pinned = make_text_record(dev_b, "live-new-pinned", now + 12_000, 1);
        live_pinned.is_pinned = true;
        live_pinned.id = Uuid::from_u128(0x0195_0000_0000_7000_8000_0000_0000_0098);
        storage
            .insert_or_merge_paste(&live_pinned, &[], true)
            .unwrap();

        storage
            .apply_mutation(
                &PasteMutation::Delete {
                    item_id: p1.id,
                    hlc: HlcTimestamp::new(now + 13_000, 1, dev_a),
                },
                true,
            )
            .unwrap();
        storage
            .promote_item(u4.id, HlcTimestamp::new(now + 14_000, 1, dev_a))
            .unwrap();
        storage
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE paste_items SET expires_at_ms = ?2 WHERE id = ?1",
                    params![u5.id.to_string(), (now - 1_000) as i64],
                )?;
                Ok(())
            })
            .unwrap();

        // Page 1 using cursor c0 (from p2): pinned section is done; unpinned starts with
        // promoted u4 (now + 14s) and live_new (now + 10s), then u1, u2, u3, u6 — ZERO
        // duplicate of p2, ZERO skipped rows from deleting p1 or inserting live_pinned!
        let page1 = storage.search_items_page(&filter, Some(&c0), true).unwrap();
        assert_eq!(page1.total_count, Some(8)); // live_pinned, p2, u4, live_new, u1, u2, u3, u6
        assert!(page1.has_more);
        assert_eq!(
            page1.items.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![u4.id, live_new.id]
        );
        let c1 = page1.next_cursor.expect("page1 cursor");

        // Page 2: equal (phys_ms, logical) tie between u1 and u2 resolved deterministically via id DESC!
        let page2 = storage.search_items_page(&filter, Some(&c1), true).unwrap();
        assert!(page2.has_more);
        assert_eq!(
            page2.items.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![u1.id, u2.id]
        );
        let c2 = page2.next_cursor.expect("page2 cursor");

        // Page 3: exact remaining 2 items [u3, u6] (u5 expired, u4 already promoted above) -> has_more == false!
        let page3 = storage.search_items_page(&filter, Some(&c2), true).unwrap();
        assert!(!page3.has_more);
        assert!(page3.next_cursor.is_none());
        assert_eq!(
            page3.items.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![u3.id, u6.id]
        );

        // Verify zero duplicate IDs across all fetched pages!
        let mut all_ids = Vec::new();
        all_ids.extend(page0.items.iter().map(|r| r.id));
        all_ids.extend(page1.items.iter().map(|r| r.id));
        all_ids.extend(page2.items.iter().map(|r| r.id));
        all_ids.extend(page3.items.iter().map(|r| r.id));
        let unique: HashSet<Uuid> = all_ids.iter().copied().collect();
        assert_eq!(all_ids.len(), unique.len(), "paging must never duplicate IDs");
    }

    #[test]
    fn late_legacy_copy_time_preserves_the_last_edit_and_order() {
        let storage = Storage::open_in_memory(&[1; 32]).unwrap();
        let device = DeviceId([2; 16]);
        let mut edited = make_text_record(device, "earliest capture", 10, 0);
        edited.updated_hlc = HlcTimestamp::new(40, 0, device);
        edited.tags = vec!["keep".into()];
        storage.insert_or_merge_paste(&edited, &[], false).unwrap();
        let recent = make_text_record(device, "later capture", 20, 0);
        storage.insert_or_merge_paste(&recent, &[], false).unwrap();
        assert_eq!(storage.search_items(&SearchFilter::default()).unwrap()[0].id, recent.id);

        let mut late = edited.clone();
        late.copied_hlc = Some(Box::new(HlcTimestamp::new(30, 0, device)));
        storage.insert_or_merge_paste(&late, &[], false).unwrap();
        let head = storage.search_items(&SearchFilter::default()).unwrap();
        assert_eq!(head[0].id, edited.id);
        assert_eq!(head[0].copied_hlc, late.copied_hlc);

        late.tags.clear();
        late.updated_hlc = HlcTimestamp::new(35, 0, device);
        late.copied_hlc = Some(Box::new(late.updated_hlc));
        storage.insert_or_merge_paste(&late, &[], false).unwrap();
        edited.copied_hlc = late.copied_hlc;
        assert_eq!(storage.get_item(edited.id).unwrap(), Some(edited));
    }

    #[test]
    fn editing_an_old_code_does_not_reopen_its_dedup_window() {
        let storage = Storage::open_in_memory(&[1; 32]).unwrap();
        let origin = DeviceId([1; 16]);
        let mut code = make_text_record(origin, "482910", 100, 0);
        code.expires_at_ms = Some(200_000);
        code.otp_info = Some(unisync_protocol::OtpInfo {
            code: "482910".into(), normalized_code: "482910".into(),
            service_name: None, domain_hint: None, sender_label: None,
            channel: unisync_protocol::OtpChannel::Sms, confidence: 95,
            consumed_at_ms: None, badge_expires_at_ms: None,
        });
        storage.insert_scoped_paste(&code, &[], true, SharingScope::Local).unwrap();
        storage.apply_mutation(&PasteMutation::SetTags {
            item_id: code.id, tags: vec!["code".into()], hlc: HlcTimestamp::new(100_000, 0, origin),
        }, false).unwrap();
        code.id = Uuid::now_v7();
        code.created_hlc = HlcTimestamp::new(100_001, 0, origin);
        code.updated_hlc = code.created_hlc;
        let result = storage.insert_scoped_paste(&code, &[], true, SharingScope::Local).unwrap();
        assert!(matches!(result, InsertOutcome::Inserted(_)));
    }

    #[test]
    fn history_copy_time_survives_metadata_undo_and_remote_revisions() {
        let desktop = Storage::open_in_memory(&[1; 32]).unwrap();
        let phone = Storage::open_in_memory(&[2; 32]).unwrap();
        let desktop_circle = replication_circle(&desktop);
        let phone_circle = replication_circle(&phone);
        let android = DeviceId([2; 16]);
        let mac = DeviceId([1; 16]);
        let now = now_unix_ms();
        let old = make_text_record(mac, "sample older note", now - 86_400_000, 1);
        let recent = make_text_record(mac, "sample recent note", now - 1000, 0);
        for record in [&old, &recent] {
            desktop.insert_scoped_paste(record, &[], true, SharingScope::Circle).unwrap();
            let state = desktop.replica_for_delivery(desktop_circle, record.id).unwrap().unwrap();
            phone.accept_replica(&state, None).unwrap();
        }
        let sync_to_desktop = || {
            let state = phone.replica_for_delivery(phone_circle, old.id).unwrap().unwrap();
            desktop.accept_replica(&state, None).unwrap().0.unwrap().0
        };
        let filter = ShelfSearchFilter {
            query: Some("sample".into()),
            limit: 1,
            ..Default::default()
        };
        let head = desktop.search_items_page(&filter, None, true).unwrap();
        assert_eq!(head.items[0].id, recent.id);
        let cursor = head.next_cursor.unwrap();
        let stamp = |logical| HlcTimestamp::new(now, logical, android);

        phone.apply_mutation(&PasteMutation::SetPinned { item_id: old.id, pinned: true, hlc: stamp(1) }, false).unwrap();
        let pinned = sync_to_desktop();
        assert!(pinned.is_pinned);
        assert_eq!(pinned.last_copied_hlc(), old.created_hlc);
        assert_eq!(desktop.search_items_page(&filter, None, false).unwrap().items[0].id, old.id);

        for mutation in [
            PasteMutation::SetPinned { item_id: old.id, pinned: false, hlc: stamp(2) },
            PasteMutation::SetTags { item_id: old.id, tags: vec!["edited".into()], hlc: stamp(3) },
            PasteMutation::EditText { item_id: old.id, new_text: "sample edited note".into(), new_html: None, hlc: stamp(4) },
            PasteMutation::Delete { item_id: old.id, hlc: stamp(5) },
            PasteMutation::Restore { item_id: old.id, hlc: stamp(6) },
        ] {
            assert!(phone.apply_mutation(&mutation, false).unwrap());
            let updated = sync_to_desktop();
            assert_eq!(updated.updated_hlc, mutation.hlc());
            assert_eq!(updated.last_copied_hlc(), old.created_hlc);
        }
        let tail = desktop.search_items_page(&filter, Some(&cursor), false).unwrap();
        assert_eq!(tail.items[0].id, old.id);
        assert_eq!(tail.items[0].plain_text_preview().as_deref(), Some("sample edited note"));
        assert!(!tail.has_more);
        assert_eq!(phone.latest_local_clipboard_copy(android).unwrap(), None);

        let recopied = phone.promote_item(old.id, stamp(7)).unwrap().unwrap();
        assert_eq!(recopied.last_copied_hlc(), stamp(7));
        let copy_state = phone.replica_for_delivery(phone_circle, old.id).unwrap().unwrap();
        let remote = sync_to_desktop();
        assert_eq!(remote.created_hlc, old.created_hlc);
        assert_eq!(remote.last_copied_hlc(), stamp(7));
        assert_eq!(desktop.search_items_page(&filter, None, true).unwrap().items[0].id, old.id);
        assert!(desktop.search_items_page(&filter, Some(&cursor), false).unwrap().items.is_empty());

        // A later delete and undo must retain the recopy time, even if the replica
        // arrives from an older peer that discarded the optional timestamp.
        for mutation in [
            PasteMutation::Delete { item_id: old.id, hlc: stamp(8) },
            PasteMutation::Restore { item_id: old.id, hlc: stamp(9) },
        ] {
            assert!(phone.apply_mutation(&mutation, false).unwrap());
            let mut state = phone.replica_for_delivery(phone_circle, old.id).unwrap().unwrap();
            state.base.copied_hlc = None;
            let remote = desktop.accept_replica(&state, None).unwrap().0.unwrap().0;
            assert_eq!(remote.updated_hlc, mutation.hlc());
            assert_eq!(remote.last_copied_hlc(), stamp(7));
        }
        assert_eq!(phone.latest_local_clipboard_copy(android).unwrap(), Some(stamp(7)));

        // Copy evidence can arrive after a newer metadata revision.
        let late_receiver = Storage::open_in_memory(&[3; 32]).unwrap();
        replication_circle(&late_receiver);
        let mut restored = phone.replica_for_delivery(phone_circle, old.id).unwrap().unwrap();
        restored.base.copied_hlc = None;
        let legacy = late_receiver.accept_replica(&restored, None).unwrap().0.unwrap().0;
        assert_eq!(legacy.last_copied_hlc(), old.created_hlc);
        let recovered = late_receiver.accept_replica(&copy_state, None).unwrap().0.unwrap().0;
        assert_eq!(recovered.updated_hlc, stamp(9));
        assert_eq!(recovered.last_copied_hlc(), stamp(7));
    }

    #[test]
    fn history_paging_explain_query_plan_and_index_migration() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("legacy_indexes.db");
        let key = [0x72u8; 32];
        let dev_a = DeviceId([0xAA; 16]);
        let now = now_unix_ms();
        let rec = make_text_record(dev_a, "migrated row", now - 86_400_000, 1);
        let edit_time = HlcTimestamp::new(now, 1, dev_a);

        // Recreate the history indexes and columns of a pre-copy-time database.
        {
            let storage = Storage::open(&db_path, &key).unwrap();
            storage
                .insert_paste_in_space(&rec, SpaceId::Work, false, &[], true)
                .unwrap();
            storage.apply_mutation(&PasteMutation::SetTags {
                item_id: rec.id, tags: vec!["updated".into()], hlc: edit_time,
            }, false).unwrap();
            storage
                .with_conn(|conn| {
                    conn.execute_batch(
                        r#"
                        DELETE FROM kv_config WHERE key = 'paste_history_copy_time_v1';
                        DROP INDEX IF EXISTS idx_paste_updated;
                        CREATE INDEX idx_paste_updated
                            ON paste_items (is_deleted, local_only_deleted, is_pinned DESC, updated_phys_ms DESC, updated_logical DESC);
                        DROP INDEX IF EXISTS idx_paste_active_chrono;
                        CREATE INDEX idx_paste_active_chrono
                            ON paste_items (is_deleted, local_only_deleted, updated_phys_ms DESC, updated_logical DESC)
                            WHERE is_deleted = 0 AND local_only_deleted = 0;
                        DROP INDEX IF EXISTS idx_paste_active_by_space;
                        CREATE INDEX idx_paste_active_by_space
                            ON paste_items (is_deleted, local_only_deleted, space_id, updated_phys_ms DESC, updated_logical DESC)
                            WHERE is_deleted = 0 AND local_only_deleted = 0;
                        DROP INDEX IF EXISTS idx_paste_active_by_origin;
                        CREATE INDEX idx_paste_active_by_origin
                            ON paste_items (is_deleted, local_only_deleted, origin_device_id, updated_phys_ms DESC, updated_logical DESC, is_otp, expires_at_ms)
                            WHERE is_deleted = 0 AND local_only_deleted = 0;
                        DROP INDEX IF EXISTS idx_paste_active_by_space_origin;
                        CREATE INDEX idx_paste_active_by_space_origin
                            ON paste_items (is_deleted, local_only_deleted, space_id, origin_device_id, updated_phys_ms DESC, updated_logical DESC, is_otp, expires_at_ms)
                            WHERE is_deleted = 0 AND local_only_deleted = 0;
                        DROP INDEX idx_paste_otp;
                        DROP INDEX idx_paste_otp_chrono;
                        DROP INDEX idx_paste_otp_pinned;
                        CREATE INDEX idx_paste_otp
                            ON paste_items (is_otp, otp_normalized_code, updated_phys_ms DESC)
                            WHERE is_otp = 1;
                        ALTER TABLE paste_items DROP COLUMN copied_phys_ms;
                        ALTER TABLE paste_items DROP COLUMN copied_logical;
                        ALTER TABLE paste_items DROP COLUMN copy_override_phys_ms;
                        ALTER TABLE paste_items DROP COLUMN copy_override_logical;
                        "#,
                    )?;
                    Ok(())
                })
                .unwrap();
        }

        // Reopen upgrades the indexes and derives the copy time from the original capture.
        let storage = Storage::open(&db_path, &key).unwrap();
        let migrated: bool = storage
            .with_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM kv_config WHERE key='paste_history_copy_time_v1')",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert!(migrated, "migration sentinel must be persisted");
        let migrated_record = storage.all_visible_items().unwrap().remove(0);
        assert_eq!(migrated_record.id, rec.id);
        assert_eq!(migrated_record.updated_hlc, edit_time);
        assert_eq!(migrated_record.last_copied_hlc(), rec.created_hlc);

        let pinned_cursor = HistoryCursor {
            v: HISTORY_CURSOR_VERSION,
            sort_order: SortOrder::PinnedFirst,
            is_pinned: false,
            copied_phys_ms: now,
            copied_logical: 1,
            id: Uuid::now_v7(),
            promoted_otp_id: None,
        };
        let chrono_cursor = HistoryCursor {
            v: HISTORY_CURSOR_VERSION,
            sort_order: SortOrder::ChronologicalOnly,
            is_pinned: false,
            copied_phys_ms: now,
            copied_logical: 1,
            id: Uuid::now_v7(),
            promoted_otp_id: None,
        };

        let cases: [(&str, ShelfSearchFilter, Option<&HistoryCursor>, &str); 10] = [
            (
                "pinned unpaged",
                ShelfSearchFilter::default().with_sort_order(SortOrder::PinnedFirst),
                None,
                "idx_paste_updated",
            ),
            (
                "pinned paged",
                ShelfSearchFilter::default().with_sort_order(SortOrder::PinnedFirst),
                Some(&pinned_cursor),
                "idx_paste_updated",
            ),
            (
                "chrono unpaged",
                ShelfSearchFilter::default().with_sort_order(SortOrder::ChronologicalOnly),
                None,
                "idx_paste_active_chrono",
            ),
            (
                "chrono paged",
                ShelfSearchFilter::default().with_sort_order(SortOrder::ChronologicalOnly),
                Some(&chrono_cursor),
                "idx_paste_active_chrono",
            ),
            (
                "space unpaged",
                ShelfSearchFilter::default()
                    .with_space(SpaceId::Work)
                    .with_sort_order(SortOrder::ChronologicalOnly),
                None,
                "idx_paste_active_by_space",
            ),
            (
                "space paged",
                ShelfSearchFilter::default()
                    .with_space(SpaceId::Work)
                    .with_sort_order(SortOrder::ChronologicalOnly),
                Some(&chrono_cursor),
                "idx_paste_active_by_space",
            ),
            (
                "origin unpaged",
                ShelfSearchFilter::default()
                    .with_origin_device(dev_a)
                    .with_sort_order(SortOrder::ChronologicalOnly),
                None,
                "idx_paste_active_by_origin",
            ),
            (
                "origin paged",
                ShelfSearchFilter::default()
                    .with_origin_device(dev_a)
                    .with_sort_order(SortOrder::ChronologicalOnly),
                Some(&chrono_cursor),
                "idx_paste_active_by_origin",
            ),
            (
                "space+origin unpaged",
                ShelfSearchFilter::default()
                    .with_space(SpaceId::Work)
                    .with_origin_device(dev_a)
                    .with_sort_order(SortOrder::ChronologicalOnly),
                None,
                "idx_paste_active_by_space_origin",
            ),
            (
                "space+origin paged",
                ShelfSearchFilter::default()
                    .with_space(SpaceId::Work)
                    .with_origin_device(dev_a)
                    .with_sort_order(SortOrder::ChronologicalOnly),
                Some(&chrono_cursor),
                "idx_paste_active_by_space_origin",
            ),
        ];

        for (label, filter, cursor, expected_index) in cases {
            let plan = storage
                .explain_search_page_query_plan(&filter, cursor)
                .unwrap();
            let joined = plan.join(" | ");
            assert!(
                joined.contains(expected_index),
                "[{label}] expected {expected_index}, got: {joined}"
            );
            assert!(
                !joined.to_ascii_uppercase().contains("TEMP B-TREE"),
                "[{label}] unexpected TEMP B-TREE: {joined}"
            );
        }
    }

    #[test]
    fn history_paging_cursor_validation_rejects_malformed_and_mismatched() {
        let storage = Storage::open_in_memory(&[0x73; 32]).unwrap();

        // Malformed encoded cursors
        for bad in [
            "",
            "   ",
            "not valid base64!",
            "eyJ2IjoxfQ==", // padded base64 rejected
            &"a".repeat(MAX_ENCODED_CURSOR_LEN + 1),
            &URL_SAFE_NO_PAD.encode(b"{not-json"),
            &URL_SAFE_NO_PAD.encode(
                serde_json::to_vec(&HistoryCursor {
                    v: 99,
                    sort_order: SortOrder::PinnedFirst,
                    is_pinned: false,
                    copied_phys_ms: 1_000,
                    copied_logical: 1,
                    id: Uuid::now_v7(),
                    promoted_otp_id: None,
                })
                .unwrap(),
            ),
            &URL_SAFE_NO_PAD.encode(
                serde_json::to_vec(&HistoryCursor {
                    v: HISTORY_CURSOR_VERSION,
                    sort_order: SortOrder::PinnedFirst,
                    is_pinned: false,
                    copied_phys_ms: u64::MAX,
                    copied_logical: 1,
                    id: Uuid::now_v7(),
                    promoted_otp_id: None,
                })
                .unwrap(),
            ),
        ] {
            assert!(
                matches!(HistoryCursor::decode(bad), Err(StorageError::InvalidCursor(_))),
                "expected InvalidCursor for {bad:?}"
            );
        }

        // Valid round-trip cursor rejected on sort_order mismatch
        let pinned_cursor = HistoryCursor {
            v: HISTORY_CURSOR_VERSION,
            sort_order: SortOrder::PinnedFirst,
            is_pinned: false,
            copied_phys_ms: 10_000,
            copied_logical: 2,
            id: Uuid::now_v7(),
            promoted_otp_id: None,
        };
        let encoded = pinned_cursor.encode();
        assert!(!encoded.contains('='));
        assert_eq!(HistoryCursor::decode(&encoded).unwrap(), pinned_cursor);

        let chrono_filter = ShelfSearchFilter::default().with_sort_order(SortOrder::ChronologicalOnly);
        assert!(matches!(
            storage.search_items_page(&chrono_filter, Some(&pinned_cursor), true),
            Err(StorageError::InvalidCursor(_))
        ));
    }

    #[test]
    fn verification_code_queries_use_the_sparse_index_even_with_no_active_codes() {
        let storage = Storage::open_in_memory(&[0x73; 32]).unwrap();
        for filter in [
            ShelfSearchFilter::default().with_active_otp_only(true).with_limit(1),
            ShelfSearchFilter::default().with_active_otp_only(true).with_sort_order(SortOrder::ChronologicalOnly),
            ShelfSearchFilter::default().with_active_otp_only(true).with_space(SpaceId::Work)
                .with_origin_device(DeviceId([0x33; 16])),
        ] {
            let plan = storage.explain_search_page_query_plan(&filter, None).unwrap();
            assert!(plan.iter().any(|step| step.contains("idx_paste_otp_")), "{plan:?}");
            assert!(!plan.iter().any(|step| step.contains("TEMP B-TREE")), "{plan:?}");
            assert_eq!(storage.search_items_page(&filter, None, true).unwrap().total_count, Some(0));
        }
    }

    #[test]
    fn history_paging_sql_clip_kind_filter_post_filter_smart_lens_and_cd14_otp() {
        let storage = Storage::open_in_memory(&[0x74; 32]).unwrap();
        let dev = DeviceId([0x33; 16]);
        let now = now_unix_ms();

        // 1. SQL-native ClipKindFilter: Text vs Code vs Rich (Html + Rtf) + Url
        let plain1 = make_text_record(dev, "plain note one", now - 10_000, 1);
        let plain2 = make_text_record(dev, "plain note two", now - 20_000, 2);

        let mut code1 = make_text_record(dev, "fn main() { println!(\"hi\"); }", now - 12_000, 3);
        code1.is_code_snippet = true;
        code1.code_language = Some("rust".into());
        let mut code2 = make_text_record(dev, "const x = 42;", now - 22_000, 4);
        code2.is_code_snippet = true;
        let mut code3 = make_text_record(dev, "def hello(): pass", now - 32_000, 5);
        code3.is_code_snippet = true;

        let mut html_rec = make_text_record(dev, "bold html", now - 15_000, 6);
        html_rec.primary_type = PasteType::Html;
        let mut rtf_rec = make_text_record(dev, "rtf doc", now - 25_000, 7);
        rtf_rec.primary_type = PasteType::Rtf;

        let email1 = make_text_record(dev, "reach alice@example.com soon", now - 16_000, 8);
        let email2 = make_text_record(dev, "reach bob@example.com soon", now - 26_000, 9);
        let email3 = make_text_record(dev, "reach carol@example.com soon", now - 36_000, 10);

        for rec in [
            &plain1, &plain2, &code1, &code2, &code3, &html_rec, &rtf_rec, &email1, &email2,
            &email3,
        ] {
            storage.insert_or_merge_paste(rec, &[], true).unwrap();
        }

        // Code kind paging (limit 2 -> [code1, code2], then [code3], total 3)
        let code_filter = ShelfSearchFilter::default()
            .with_clip_kind(ClipKindFilter::Code)
            .with_limit(2);
        let cp0 = storage.search_items_page(&code_filter, None, true).unwrap();
        assert_eq!(cp0.total_count, Some(3));
        assert!(cp0.has_more);
        assert_eq!(
            cp0.items.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![code1.id, code2.id]
        );
        let cp1 = storage
            .search_items_page(&code_filter, cp0.next_cursor.as_ref(), true)
            .unwrap();
        assert_eq!(cp1.total_count, Some(3));
        assert!(!cp1.has_more);
        assert_eq!(cp1.items.iter().map(|r| r.id).collect::<Vec<_>>(), vec![code3.id]);

        // Rich kind matches BOTH Html and Rtf
        let rich_page = storage
            .search_items_page(
                &ShelfSearchFilter::default()
                    .with_clip_kind(ClipKindFilter::Rich)
                    .with_limit(10),
                None,
                true,
            )
            .unwrap();
        assert_eq!(rich_page.total_count, Some(2));
        assert_eq!(
            rich_page.items.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![html_rec.id, rtf_rec.id]
        );

        // Text kind excludes Code snippets and Rich records
        let text_page = storage
            .search_items_page(
                &ShelfSearchFilter::default()
                    .with_clip_kind(ClipKindFilter::Text)
                    .with_limit(10),
                None,
                true,
            )
            .unwrap();
        assert_eq!(text_page.total_count, Some(5)); // plain1, plain2, email1..3
        assert!(text_page.items.iter().all(|r| !r.is_code_snippet));

        // 2. Post-filtered SmartLens (WebContacts) paging across pages
        let lens_filter = ShelfSearchFilter::default()
            .with_smart_lens(SmartLens::WebContacts)
            .with_limit(2);
        let lp0 = storage.search_items_page(&lens_filter, None, true).unwrap();
        assert_eq!(lp0.total_count, Some(3));
        assert!(lp0.has_more);
        assert_eq!(
            lp0.items.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![email1.id, email2.id]
        );
        let lp1 = storage
            .search_items_page(&lens_filter, lp0.next_cursor.as_ref(), false)
            .unwrap();
        assert_eq!(lp1.total_count, None);
        assert!(!lp1.has_more);
        assert_eq!(
            lp1.items.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![email3.id]
        );

        // 3. CD-14 ChronologicalOnly OTP Slot-1 promotion across pages (including boundary & limit=1)
        let otp_storage = Storage::open_in_memory(&[0x75; 32]).unwrap();
        let a = make_text_record(dev, "chrono-A", now - 1_000, 1);
        let b = make_text_record(dev, "chrono-B", now - 2_000, 2);
        let c = make_text_record(dev, "chrono-C", now - 3_000, 3);
        let mut otp = make_text_record(dev, "918273", now - 4_000, 4);
        otp.expires_at_ms = Some(now + 300_000);
        otp.otp_info = Some(unisync_protocol::OtpInfo {
            code: "918273".into(),
            normalized_code: "918273".into(),
            service_name: Some("Stripe".into()),
            domain_hint: Some("stripe.com".into()),
            channel: unisync_protocol::OtpChannel::Sms,
            sender_label: Some("Stripe".into()),
            confidence: 95,
            consumed_at_ms: None,
            badge_expires_at_ms: None,
        });
        let d = make_text_record(dev, "chrono-D", now - 5_000, 5);
        for rec in [&a, &b, &c, &otp, &d] {
            otp_storage.insert_or_merge_paste(rec, &[], true).unwrap();
        }

        // Case A: limit = 2 -> OTP sits right between page 1's limit (c) and lookahead (d)!
        let f2 = ShelfSearchFilter::default()
            .with_sort_order(SortOrder::ChronologicalOnly)
            .with_limit(2);
        let o0 = otp_storage.search_items_page(&f2, None, true).unwrap();
        assert_eq!(o0.total_count, Some(5));
        assert!(o0.has_more);
        assert_eq!(
            o0.items.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![otp.id, a.id]
        );
        let o1 = otp_storage
            .search_items_page(&f2, o0.next_cursor.as_ref(), true)
            .unwrap();
        assert!(o1.has_more);
        assert_eq!(
            o1.items.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![b.id, c.id]
        );
        let o2 = otp_storage
            .search_items_page(&f2, o1.next_cursor.as_ref(), true)
            .unwrap();
        assert!(!o2.has_more);
        assert_eq!(
            o2.items.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![d.id]
        );

        // Case B: limit = 4 -> OTP is ALREADY the last item of page 0 ([a, b, c, otp] -> [otp, a, b, c])
        let f4 = ShelfSearchFilter::default()
            .with_sort_order(SortOrder::ChronologicalOnly)
            .with_limit(4);
        let p4_0 = otp_storage.search_items_page(&f4, None, true).unwrap();
        assert!(p4_0.has_more);
        assert_eq!(
            p4_0.items.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![otp.id, a.id, b.id, c.id]
        );
        let p4_1 = otp_storage
            .search_items_page(&f4, p4_0.next_cursor.as_ref(), true)
            .unwrap();
        assert!(!p4_1.has_more);
        assert_eq!(
            p4_1.items.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![d.id]
        );

        // Case C: limit = 1 with older OTP -> page 0 emits [otp], then [a], [b], [c], [d]
        let f1 = ShelfSearchFilter::default()
            .with_sort_order(SortOrder::ChronologicalOnly)
            .with_limit(1);
        let mut cursor = None;
        let mut collected = Vec::new();
        loop {
            let page = otp_storage
                .search_items_page(&f1, cursor.as_ref(), false)
                .unwrap();
            collected.extend(page.items.iter().map(|r| r.id));
            if !page.has_more {
                break;
            }
            cursor = page.next_cursor;
            assert!(cursor.is_some());
        }
        assert_eq!(collected, vec![otp.id, a.id, b.id, c.id, d.id]);
    }
}
