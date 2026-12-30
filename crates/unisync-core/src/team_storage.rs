//! Disjoint SQLCipher 4 storage layer for LAN Team Circles, scoped blob capability grants,
//! and the strictly quarantined Team Inbox (`CD-13`, `CD-14`, `swarm-03` Part 4).
//!
//! Security invariants:
//! - The Team tables are structurally disjoint from Personal `circle_state`, `paste_items`,
//!   and `paste_fts`.
//! - Incoming Team items NEVER touch `paste_items` or `paste_fts` until the user explicitly calls
//!   [`Storage::promote_team_inbox_item_to_personal`], which is idempotent via `promoted_paste_id`.
//! - Outgoing blob streaming is strictly capability-gated by [`Storage::authorize_team_blob_pull`]
//!   on `(dispatch_id, recipient_device_id, blob_hash)` with `status = 'streaming'` and
//!   `decision IN ('accepted', 'verified')`.

use crate::storage::{
    fts_prefix_query, platform_as_u8, platform_from_u8, tokenize_fts_text,
    write_paste_row_with_space, Storage, StorageError,
};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::ops::Deref;
use unisync_protocol::{
    BatchId, DeviceId, DispatchId, HlcTimestamp, PasteRecord, PasteType, PlatformKind, SpaceId,
    TeamAutoAcceptPolicy, TeamCircleId, TeamCircleSnapshot, TeamConsentDecision, TeamEpoch, TeamItemPayload, TeamJoinPolicy,
    TeamOfferItemSummary, TeamRole, TeamTtlMode, UserId,
};
use uuid::Uuid;

/// How long a former member can still explain that a team ended.
const TEAM_FAREWELL_MS: u64 = 30 * 24 * 3_600_000;
/// An offer nobody answers does not stay open forever, whatever the sender set.
const TEAM_UNANSWERED_OFFER_MS: u64 = 30 * 24 * 3_600_000;

/// One recipient device of a new batch, ready to be stored.
pub(crate) struct NewTeamDispatch {
    pub row: TeamDispatchRow,
    pub items: Vec<TeamDispatchItemRow>,
    pub bindings: Vec<[u8; 32]>,
}

/// Initializes the Team Circle SQLCipher tables and indexes idempotently.
pub(crate) fn init_team_schema(conn: &Connection) -> Result<(), StorageError> {
    conn.execute_batch(
        r#"
        -- 1. Local Human Person Identity (singleton; private seed stays in SecretVault)
        CREATE TABLE IF NOT EXISTS user_identity (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            user_id TEXT NOT NULL,
            display_name TEXT NOT NULL,
            avatar_seed INTEGER NOT NULL,
            user_ed25519_pub BLOB NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );

        -- 2. Signed Team Circles (invariant Aether Cyan; 2-letter monogram per CD-13 & §6.7)
        CREATE TABLE IF NOT EXISTS team_circles (
            team_circle_id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            monogram TEXT NOT NULL,
            local_role INTEGER NOT NULL,
            ttl_mode TEXT NOT NULL,
            expires_at_ms INTEGER,
            join_policy TEXT NOT NULL,
            lan_only INTEGER NOT NULL DEFAULT 1,
            allow_mesh_vpn INTEGER NOT NULL DEFAULT 0,
            auto_accept_policy TEXT NOT NULL DEFAULT 'ask_every_time',
            epoch INTEGER NOT NULL,
            status TEXT NOT NULL DEFAULT 'active',
            snapshot_cbor BLOB NOT NULL,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_team_circles_status_exp
            ON team_circles (status, expires_at_ms);

        -- Commit verified removals before replacing the materialized roster.
        -- A failed write cannot make startup trust the preceding roster.
        CREATE TABLE IF NOT EXISTS team_pending_removals (
            team_circle_id TEXT PRIMARY KEY REFERENCES team_circles(team_circle_id) ON DELETE CASCADE,
            snapshot_cbor BLOB,
            wipe_status TEXT,
            CHECK ((snapshot_cbor IS NULL) != (wipe_status IS NULL))
        );

        -- 3. Materialized User -> Devices Index (fast roster rendering & blinded ptag resolution)
        CREATE TABLE IF NOT EXISTS team_member_devices (
            team_circle_id TEXT NOT NULL REFERENCES team_circles(team_circle_id) ON DELETE CASCADE,
            user_id TEXT NOT NULL,
            user_display_name TEXT NOT NULL,
            avatar_seed INTEGER NOT NULL,
            user_role INTEGER NOT NULL,
            device_id TEXT NOT NULL,
            device_name TEXT NOT NULL,
            platform INTEGER NOT NULL,
            ed25519_pub BLOB NOT NULL,
            auto_accept_sender INTEGER NOT NULL DEFAULT 0,
            last_seen_ms INTEGER,
            last_team_endpoint TEXT,
            PRIMARY KEY (team_circle_id, device_id)
        );

        CREATE INDEX IF NOT EXISTS idx_team_member_devices_user
            ON team_member_devices (team_circle_id, user_id);

        -- 4. Sender-Local Split-Route Batch Grouping (NEVER transmitted over wire)
        CREATE TABLE IF NOT EXISTS team_dispatch_batches (
            batch_id TEXT PRIMARY KEY,
            team_circle_id TEXT NOT NULL REFERENCES team_circles(team_circle_id) ON DELETE CASCADE,
            total_unique_items INTEGER NOT NULL,
            total_recipients INTEGER NOT NULL,
            total_target_devices INTEGER NOT NULL,
            created_at_ms INTEGER NOT NULL
        );

        -- 5. Per-Recipient-Device Dispatch Ledger (Receipt Matrix + Consent Queue + Offline Outbox)
        CREATE TABLE IF NOT EXISTS team_dispatches (
            dispatch_id TEXT PRIMARY KEY,
            batch_id TEXT REFERENCES team_dispatch_batches(batch_id) ON DELETE SET NULL,
            team_circle_id TEXT NOT NULL REFERENCES team_circles(team_circle_id) ON DELETE CASCADE,
            direction TEXT NOT NULL,
            sender_user_id TEXT NOT NULL,
            sender_user_name TEXT NOT NULL,
            sender_device_id TEXT NOT NULL,
            sender_device_name TEXT NOT NULL,
            recipient_user_id TEXT NOT NULL,
            recipient_user_name TEXT NOT NULL,
            recipient_device_id TEXT NOT NULL,
            recipient_device_name TEXT NOT NULL,
            status TEXT NOT NULL,
            note TEXT,
            total_items INTEGER NOT NULL,
            accepted_items INTEGER NOT NULL DEFAULT 0,
            total_bytes INTEGER NOT NULL,
            transferred_bytes INTEGER NOT NULL DEFAULT 0,
            aggregate_blake3 BLOB,
            error_reason TEXT,
            expires_at_ms INTEGER,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            last_attempt_ms INTEGER NOT NULL DEFAULT 0,
            probe_after_ms INTEGER
        );

        CREATE INDEX IF NOT EXISTS idx_team_dispatches_batch
            ON team_dispatches (batch_id);
        CREATE INDEX IF NOT EXISTS idx_team_dispatches_outbox
            ON team_dispatches (direction, status, recipient_device_id)
            WHERE direction = 'outgoing' AND status IN ('queued_offline', 'offering');
        CREATE INDEX IF NOT EXISTS idx_team_dispatches_team_recent
            ON team_dispatches (team_circle_id, created_at_ms DESC);

        -- One immutable decision per dispatch. For incoming offers delivered=0
        -- is a durable response outbox. For outgoing offers this is the peer's
        -- decision, recorded before acknowledging its response stream.
        CREATE TABLE IF NOT EXISTS team_dispatch_consents (
            dispatch_id TEXT PRIMARY KEY REFERENCES team_dispatches(dispatch_id) ON DELETE CASCADE,
            decision TEXT NOT NULL,
            automatic INTEGER NOT NULL,
            delivered INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_team_unsent_consents
            ON team_dispatch_consents(dispatch_id) WHERE delivered = 0;

        -- 6. Per-Item Dispatch Manifest, Scoped Blob Capability Grant & BLAKE3 Receipt
        CREATE TABLE IF NOT EXISTS team_dispatch_items (
            dispatch_id TEXT NOT NULL REFERENCES team_dispatches(dispatch_id) ON DELETE CASCADE,
            item_index INTEGER NOT NULL,
            team_item_id TEXT NOT NULL,
            source_paste_id TEXT,
            primary_type INTEGER NOT NULL,
            title_preview TEXT NOT NULL,
            content_hash BLOB NOT NULL,
            blob_hash BLOB,
            total_size_bytes INTEGER NOT NULL,
            sender_overridden_secret INTEGER NOT NULL DEFAULT 0,
            decision TEXT NOT NULL DEFAULT 'pending',
            verified_blake3 BLOB,
            summary_cbor BLOB NOT NULL,
            PRIMARY KEY (dispatch_id, item_index)
        );

        -- Local-only review context. Never include Space membership in a wire summary.
        CREATE TABLE IF NOT EXISTS team_dispatch_spaces (
            dispatch_id TEXT NOT NULL,
            item_index INTEGER NOT NULL,
            source_space INTEGER NOT NULL CHECK(source_space IN (0, 1)),
            target_space INTEGER NOT NULL CHECK(target_space IN (0, 1)),
            PRIMARY KEY (dispatch_id, item_index),
            FOREIGN KEY (dispatch_id, item_index)
                REFERENCES team_dispatch_items(dispatch_id, item_index) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS team_dispatch_payloads (
            dispatch_id TEXT NOT NULL,
            item_index INTEGER NOT NULL,
            digest BLOB NOT NULL CHECK(length(digest) = 32),
            PRIMARY KEY (dispatch_id, item_index),
            FOREIGN KEY (dispatch_id, item_index)
                REFERENCES team_dispatch_items(dispatch_id, item_index) ON DELETE CASCADE
        );

        -- The sender can fail after a receiver has already acknowledged
        -- consent. Keep the closing message until the peer confirms it.
        CREATE TABLE IF NOT EXISTS team_early_cancellations (
            team_circle_id TEXT NOT NULL REFERENCES team_circles(team_circle_id) ON DELETE CASCADE,
            sender_device_id TEXT NOT NULL,
            dispatch_id TEXT NOT NULL,
            PRIMARY KEY (team_circle_id, sender_device_id, dispatch_id)
        );

        -- A validated receipt is enough to commit delivery without asking
        -- an older peer to implement the new recovery exchange.
        CREATE TABLE IF NOT EXISTS team_pending_receipts (
            dispatch_id TEXT PRIMARY KEY REFERENCES team_dispatches(dispatch_id) ON DELETE CASCADE,
            aggregate_blake3 BLOB NOT NULL CHECK(length(aggregate_blake3) = 32),
            verified_at_ms INTEGER
        );

        CREATE TABLE IF NOT EXISTS team_dispatch_closures (
            dispatch_id TEXT PRIMARY KEY REFERENCES team_dispatches(dispatch_id) ON DELETE CASCADE,
            attempted_ms INTEGER NOT NULL DEFAULT 0
        );
        -- Earlier releases did not queue cancellations. Queue the ones they
        -- left behind, once, and replace their trigger.
        INSERT OR IGNORE INTO team_dispatch_closures(dispatch_id)
        SELECT dispatch_id FROM team_dispatches
        WHERE direction='outgoing' AND status='cancelled' AND NOT EXISTS (
            SELECT 1 FROM sqlite_master
            WHERE type='trigger' AND name='queue_team_dispatch_closure' AND sql LIKE '%cancelled%'
        );
        DROP TRIGGER IF EXISTS queue_team_dispatch_closure;
        CREATE TRIGGER queue_team_dispatch_closure
        AFTER UPDATE OF status ON team_dispatches
        WHEN NEW.direction='outgoing' AND NEW.status IN ('failed','cancelled')
             AND OLD.status IN ('offering','queued_offline','awaiting_consent','streaming')
        BEGIN
            INSERT OR IGNORE INTO team_dispatch_closures(dispatch_id) VALUES (NEW.dispatch_id);
        END;

        -- The signed history of a team this device left or that was dissolved.
        -- Members that were offline ask for it. It holds no key.
        CREATE TABLE IF NOT EXISTS team_farewells (
            team_circle_id TEXT PRIMARY KEY,
            chain_cbor BLOB NOT NULL,
            expires_at_ms INTEGER NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_team_dispatch_blob_grant
            ON team_dispatch_items (dispatch_id, blob_hash)
            WHERE blob_hash IS NOT NULL;

        -- 7. Strictly Quarantined Recipient Team Inbox (NEVER touches Personal paste_items/paste_fts)
        CREATE TABLE IF NOT EXISTS team_inbox_items (
            team_item_id TEXT PRIMARY KEY,
            dispatch_id TEXT NOT NULL REFERENCES team_dispatches(dispatch_id) ON DELETE CASCADE,
            team_circle_id TEXT NOT NULL REFERENCES team_circles(team_circle_id) ON DELETE CASCADE,
            sender_user_id TEXT NOT NULL,
            sender_user_name TEXT NOT NULL,
            sender_device_name TEXT NOT NULL,
            primary_type INTEGER NOT NULL,
            title_preview TEXT NOT NULL,
            content_hash BLOB NOT NULL,
            total_size_bytes INTEGER NOT NULL,
            marked_sensitive INTEGER NOT NULL DEFAULT 0,
            is_read INTEGER NOT NULL DEFAULT 0,
            is_dismissed INTEGER NOT NULL DEFAULT 0,
            promoted_paste_id TEXT,
            saved_file_dir TEXT,
            expires_at_ms INTEGER,
            received_at_ms INTEGER NOT NULL,
            payload_cbor BLOB NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_team_inbox_feed
            ON team_inbox_items (is_dismissed, team_circle_id, received_at_ms DESC);
        CREATE INDEX IF NOT EXISTS idx_team_inbox_expires
            ON team_inbox_items (expires_at_ms) WHERE expires_at_ms IS NOT NULL;

        -- 8. Dedicated FTS5 Index for Team Inbox (100% isolated from Personal paste_fts)
        CREATE VIRTUAL TABLE IF NOT EXISTS team_inbox_fts USING fts5(
            team_item_id UNINDEXED,
            search_text,
            sender_name,
            team_name
        );
        "#,
    )?;

    if !conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('team_member_devices') WHERE name='last_team_endpoint')",
        [], |row| row.get::<_, bool>(0),
    )? {
        conn.execute("ALTER TABLE team_member_devices ADD COLUMN last_team_endpoint TEXT", [])?;
    }
    if !conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('team_pending_receipts') WHERE name='verified_at_ms')",
        [], |row| row.get::<_, bool>(0),
    )? {
        conn.execute("ALTER TABLE team_pending_receipts ADD COLUMN verified_at_ms INTEGER", [])?;
    }
    // Both scheduling fields can be absent on an existing database.
    let cols = conn.prepare("PRAGMA table_info(team_dispatches)")?
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    if !cols.iter().any(|c| c == "last_attempt_ms") {
        conn.execute(
            "ALTER TABLE team_dispatches ADD COLUMN last_attempt_ms INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if !cols.iter().any(|c| c == "probe_after_ms") {
        conn.execute("ALTER TABLE team_dispatches ADD COLUMN probe_after_ms INTEGER", [])?;
    }
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_team_dispatches_retry_order
            ON team_dispatches (direction, status, last_attempt_ms ASC, created_at_ms ASC)
            WHERE direction = 'outgoing' AND status IN ('queued_offline', 'offering')",
        [],
    )?;
    Ok(())
}

/// Scoped accessor for Team Circle persistence methods sharing the same SQLCipher connection.
#[derive(Clone, Copy)]
pub struct TeamStore<'a> {
    storage: &'a Storage,
}

impl<'a> Deref for TeamStore<'a> {
    type Target = Storage;

    fn deref(&self) -> &Self::Target {
        self.storage
    }
}

/// Persisted public human identity metadata (singleton `id = 1`; private Ed25519 seed stays in `SecretVault`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredUserIdentity {
    pub user_id: UserId,
    pub display_name: String,
    pub avatar_seed: u32,
    pub user_ed25519_pub: [u8; 32],
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamCircleStatus {
    Active,
    Expired,
    Revoked,
    Left,
    Dissolved,
}

pub(crate) enum PendingTeamRemoval {
    Replace(Box<TeamCircleSnapshot>),
    Wipe(TeamCircleStatus),
}

impl TeamCircleStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Expired => "expired",
            Self::Revoked => "revoked",
            Self::Left => "left",
            Self::Dissolved => "dissolved",
        }
    }

    pub fn from_db_str(s: &str) -> Result<Self, StorageError> {
        match s {
            "active" => Ok(Self::Active),
            "expired" => Ok(Self::Expired),
            "revoked" => Ok(Self::Revoked),
            "left" => Ok(Self::Left),
            "dissolved" => Ok(Self::Dissolved),
            other => Err(StorageError::Corrupt(format!(
                "invalid team_circles.status: {other}"
            ))),
        }
    }
}

/// Summary row for a locally persisted Team Circle (excluding raw `snapshot_cbor`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamCircleRecord {
    pub team_circle_id: TeamCircleId,
    pub name: String,
    pub monogram: String,
    pub local_role: TeamRole,
    pub ttl_mode: TeamTtlMode,
    pub expires_at_ms: Option<u64>,
    pub join_policy: TeamJoinPolicy,
    pub lan_only: bool,
    pub allow_mesh_vpn: bool,
    pub auto_accept_policy: TeamAutoAcceptPolicy,
    pub epoch: u64,
    pub status: TeamCircleStatus,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

/// Materialized `User -> Device` row from `team_member_devices`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamMemberDeviceRow {
    pub team_circle_id: TeamCircleId,
    pub user_id: UserId,
    pub user_display_name: String,
    pub avatar_seed: u32,
    pub user_role: TeamRole,
    pub device_id: DeviceId,
    pub device_name: String,
    pub platform: PlatformKind,
    pub ed25519_pub: [u8; 32],
    pub auto_accept_sender: bool,
    pub last_seen_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamDispatchDirection {
    Outgoing,
    Incoming,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TeamStreamGrant {
    Granted,
    Inactive,
    Expired,
    PayloadChanged,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PeerConsentOutcome {
    Recorded,
    Duplicate,
    Closed,
    Rejected,
}

impl TeamDispatchDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Outgoing => "outgoing",
            Self::Incoming => "incoming",
        }
    }

    pub fn from_db_str(s: &str) -> Result<Self, StorageError> {
        match s {
            "outgoing" => Ok(Self::Outgoing),
            "incoming" => Ok(Self::Incoming),
            other => Err(StorageError::Corrupt(format!(
                "invalid team_dispatches.direction: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamDispatchStatus {
    QueuedOffline,
    Offering,
    AwaitingConsent,
    Streaming,
    AcceptedVerified,
    Declined,
    Cancelled,
    Failed,
    Expired,
}

impl TeamDispatchStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::QueuedOffline => "queued_offline",
            Self::Offering => "offering",
            Self::AwaitingConsent => "awaiting_consent",
            Self::Streaming => "streaming",
            Self::AcceptedVerified => "accepted_verified",
            Self::Declined => "declined",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
            Self::Expired => "expired",
        }
    }

    pub fn from_db_str(s: &str) -> Result<Self, StorageError> {
        match s {
            "queued_offline" => Ok(Self::QueuedOffline),
            "offering" => Ok(Self::Offering),
            "awaiting_consent" => Ok(Self::AwaitingConsent),
            "streaming" => Ok(Self::Streaming),
            "accepted_verified" => Ok(Self::AcceptedVerified),
            "declined" => Ok(Self::Declined),
            "cancelled" => Ok(Self::Cancelled),
            "failed" => Ok(Self::Failed),
            "expired" => Ok(Self::Expired),
            other => Err(StorageError::Corrupt(format!(
                "invalid team_dispatches.status: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamDispatchItemDecision {
    Pending,
    Accepted,
    Skipped,
    Verified,
    Failed,
}

impl TeamDispatchItemDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Accepted => "accepted",
            Self::Skipped => "skipped",
            Self::Verified => "verified",
            Self::Failed => "failed",
        }
    }

    pub fn from_db_str(s: &str) -> Result<Self, StorageError> {
        match s {
            "pending" => Ok(Self::Pending),
            "accepted" => Ok(Self::Accepted),
            "skipped" => Ok(Self::Skipped),
            "verified" => Ok(Self::Verified),
            "failed" => Ok(Self::Failed),
            other => Err(StorageError::Corrupt(format!(
                "invalid team_dispatch_items.decision: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamDispatchBatchRow {
    pub batch_id: BatchId,
    pub team_circle_id: TeamCircleId,
    pub total_unique_items: u32,
    pub total_recipients: u32,
    pub total_target_devices: u32,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamDispatchRow {
    pub dispatch_id: DispatchId,
    pub batch_id: Option<BatchId>,
    pub team_circle_id: TeamCircleId,
    pub direction: TeamDispatchDirection,
    pub sender_user_id: UserId,
    pub sender_user_name: String,
    pub sender_device_id: DeviceId,
    pub sender_device_name: String,
    pub recipient_user_id: UserId,
    pub recipient_user_name: String,
    pub recipient_device_id: DeviceId,
    pub recipient_device_name: String,
    pub status: TeamDispatchStatus,
    pub note: Option<String>,
    pub total_items: u32,
    pub accepted_items: u32,
    pub total_bytes: u64,
    pub transferred_bytes: u64,
    pub aggregate_blake3: Option<[u8; 32]>,
    pub error_reason: Option<String>,
    pub expires_at_ms: Option<u64>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

impl TeamDispatchRow {
    /// Compare the immutable wire fields of an incoming offer independent of its
    /// local lifecycle status. A reconnect can change the local timestamp and device name.
    pub(crate) fn matches_offer_metadata(&self, offer: &Self) -> bool {
        self.direction == TeamDispatchDirection::Incoming
            && self.dispatch_id == offer.dispatch_id
            && self.team_circle_id == offer.team_circle_id
            && self.sender_device_id == offer.sender_device_id
            && self.sender_user_id == offer.sender_user_id
            && self.sender_device_name == offer.sender_device_name
            && self.sender_user_name == offer.sender_user_name
            && self.recipient_device_id == offer.recipient_device_id
            && self.recipient_user_id == offer.recipient_user_id
            && self.note == offer.note
            && self.total_items == offer.total_items
            && self.total_bytes == offer.total_bytes
            && self.expires_at_ms == offer.expires_at_ms
            && self.created_at_ms == offer.created_at_ms
    }

    /// Compare the immutable wire fields before re-acknowledging a pending
    /// manifest. A reconnect can change the local timestamp and device name.
    pub(crate) fn matches_pending_offer(&self, offer: &Self) -> bool {
        self.status == TeamDispatchStatus::AwaitingConsent && self.matches_offer_metadata(offer)
    }


}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamDispatchItemRow {
    pub dispatch_id: DispatchId,
    pub item_index: u32,
    pub team_item_id: Uuid,
    pub source_paste_id: Option<Uuid>,
    pub primary_type: PasteType,
    pub title_preview: String,
    pub content_hash: [u8; 32],
    pub blob_hash: Option<[u8; 32]>,
    pub total_size_bytes: u64,
    pub sender_overridden_secret: bool,
    pub decision: TeamDispatchItemDecision,
    pub verified_blake3: Option<[u8; 32]>,
    pub summary: TeamOfferItemSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamInboxItemRow {
    pub team_item_id: Uuid,
    pub dispatch_id: DispatchId,
    pub team_circle_id: TeamCircleId,
    pub sender_user_id: UserId,
    pub sender_user_name: String,
    pub sender_device_name: String,
    pub primary_type: PasteType,
    pub title_preview: String,
    pub content_hash: [u8; 32],
    pub total_size_bytes: u64,
    pub marked_sensitive: bool,
    pub is_read: bool,
    pub is_dismissed: bool,
    pub promoted_paste_id: Option<Uuid>,
    pub saved_file_dir: Option<String>,
    pub expires_at_ms: Option<u64>,
    pub received_at_ms: u64,
    pub payload: TeamItemPayload,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamPurgeSummary {
    pub expired_circles: usize,
    pub expired_dispatches: usize,
    pub purged_inbox_items: usize,
}

fn role_to_i64(role: TeamRole) -> i64 {
    match role {
        TeamRole::Host => 0,
        TeamRole::CoHost => 1,
        TeamRole::Member => 2,
    }
}

fn role_from_i64(v: i64) -> Result<TeamRole, StorageError> {
    match v {
        0 => Ok(TeamRole::Host),
        1 => Ok(TeamRole::CoHost),
        2 => Ok(TeamRole::Member),
        other => Err(StorageError::Corrupt(format!("invalid TeamRole: {other}"))),
    }
}

fn ttl_mode_to_str(mode: TeamTtlMode) -> &'static str {
    match mode {
        TeamTtlMode::EphemeralSession => "ephemeral_session",
        TeamTtlMode::Today => "today",
        TeamTtlMode::Persistent => "persistent",
    }
}

fn ttl_mode_from_str(s: &str) -> Result<TeamTtlMode, StorageError> {
    match s {
        "ephemeral_session" => Ok(TeamTtlMode::EphemeralSession),
        "today" => Ok(TeamTtlMode::Today),
        "persistent" => Ok(TeamTtlMode::Persistent),
        other => Err(StorageError::Corrupt(format!(
            "invalid TeamTtlMode: {other}"
        ))),
    }
}

fn join_policy_to_str(p: TeamJoinPolicy) -> &'static str {
    match p {
        TeamJoinPolicy::CodeAndNearby => "code_and_nearby",
        TeamJoinPolicy::CodeOrQrOnly => "code_or_qr_only",
        TeamJoinPolicy::Locked => "locked",
    }
}

fn join_policy_from_str(s: &str) -> Result<TeamJoinPolicy, StorageError> {
    match s {
        "code_and_nearby" => Ok(TeamJoinPolicy::CodeAndNearby),
        "code_or_qr_only" => Ok(TeamJoinPolicy::CodeOrQrOnly),
        "locked" => Ok(TeamJoinPolicy::Locked),
        other => Err(StorageError::Corrupt(format!(
            "invalid TeamJoinPolicy: {other}"
        ))),
    }
}

fn auto_accept_to_str(p: TeamAutoAcceptPolicy) -> &'static str {
    match p {
        TeamAutoAcceptPolicy::AskEveryTime => "ask_every_time",
        TeamAutoAcceptPolicy::AutoAcceptUnder10Mb => "under_10mb",
        TeamAutoAcceptPolicy::AutoAcceptAll => "all",
    }
}

fn auto_accept_from_str(s: &str) -> Result<TeamAutoAcceptPolicy, StorageError> {
    match s {
        "ask_every_time" => Ok(TeamAutoAcceptPolicy::AskEveryTime),
        "under_10mb" | "auto_accept_under_10mb" => Ok(TeamAutoAcceptPolicy::AutoAcceptUnder10Mb),
        "all" | "auto_accept_all" => Ok(TeamAutoAcceptPolicy::AutoAcceptAll),
        other => Err(StorageError::Corrupt(format!(
            "invalid TeamAutoAcceptPolicy: {other}"
        ))),
    }
}

fn bytes_to_32(bytes: Vec<u8>, field: &str) -> Result<[u8; 32], StorageError> {
    bytes.try_into().map_err(|v: Vec<u8>| {
        StorageError::Corrupt(format!("{field} expected 32 bytes, got {}", v.len()))
    })
}

fn parse_uuid(raw: &str, field: &str) -> Result<Uuid, StorageError> {
    Uuid::parse_str(raw)
        .map_err(|e| StorageError::Corrupt(format!("invalid {field} UUID ({raw}): {e}")))
}

fn parse_team_id(raw: &str) -> Result<TeamCircleId, StorageError> {
    TeamCircleId::from_hex(raw)
        .map_err(|e| StorageError::Corrupt(format!("invalid TeamCircleId ({raw}): {e}")))
}

fn parse_user_id(raw: &str) -> Result<UserId, StorageError> {
    UserId::from_hex(raw).map_err(|e| StorageError::Corrupt(format!("invalid UserId ({raw}): {e}")))
}

fn parse_device_id(raw: &str) -> Result<DeviceId, StorageError> {
    DeviceId::from_hex(raw)
        .map_err(|e| StorageError::Corrupt(format!("invalid DeviceId ({raw}): {e}")))
}

fn row_to_team_circle_record(row: &Row<'_>) -> rusqlite::Result<Result<TeamCircleRecord, StorageError>> {
    let tid_s: String = row.get(0)?;
    let name: String = row.get(1)?;
    let monogram: String = row.get(2)?;
    let role_i: i64 = row.get(3)?;
    let ttl_s: String = row.get(4)?;
    let expires_at_ms: Option<i64> = row.get(5)?;
    let join_s: String = row.get(6)?;
    let lan_only: bool = row.get(7)?;
    let allow_mesh_vpn: bool = row.get(8)?;
    let auto_accept_s: String = row.get(9)?;
    let epoch: i64 = row.get(10)?;
    let status_s: String = row.get(11)?;
    let created_at_ms: i64 = row.get(12)?;
    let updated_at_ms: i64 = row.get(13)?;

    Ok((|| {
        Ok(TeamCircleRecord {
            team_circle_id: parse_team_id(&tid_s)?,
            name,
            monogram,
            local_role: role_from_i64(role_i)?,
            ttl_mode: ttl_mode_from_str(&ttl_s)?,
            expires_at_ms: expires_at_ms.map(|v| v as u64),
            join_policy: join_policy_from_str(&join_s)?,
            lan_only,
            allow_mesh_vpn,
            auto_accept_policy: auto_accept_from_str(&auto_accept_s)?,
            epoch: epoch as u64,
            status: TeamCircleStatus::from_db_str(&status_s)?,
            created_at_ms: created_at_ms as u64,
            updated_at_ms: updated_at_ms as u64,
        })
    })())
}

fn row_to_team_dispatch(row: &Row<'_>) -> rusqlite::Result<Result<TeamDispatchRow, StorageError>> {
    let dispatch_id_s: String = row.get(0)?;
    let batch_id_s: Option<String> = row.get(1)?;
    let team_id_s: String = row.get(2)?;
    let direction_s: String = row.get(3)?;
    let sender_user_id_s: String = row.get(4)?;
    let sender_user_name: String = row.get(5)?;
    let sender_device_id_s: String = row.get(6)?;
    let sender_device_name: String = row.get(7)?;
    let recipient_user_id_s: String = row.get(8)?;
    let recipient_user_name: String = row.get(9)?;
    let recipient_device_id_s: String = row.get(10)?;
    let recipient_device_name: String = row.get(11)?;
    let status_s: String = row.get(12)?;
    let note: Option<String> = row.get(13)?;
    let total_items: i64 = row.get(14)?;
    let accepted_items: i64 = row.get(15)?;
    let total_bytes: i64 = row.get(16)?;
    let transferred_bytes: i64 = row.get(17)?;
    let aggregate_blake3_raw: Option<Vec<u8>> = row.get(18)?;
    let error_reason: Option<String> = row.get(19)?;
    let expires_at_ms: Option<i64> = row.get(20)?;
    let created_at_ms: i64 = row.get(21)?;
    let updated_at_ms: i64 = row.get(22)?;

    Ok((|| {
        Ok(TeamDispatchRow {
            dispatch_id: DispatchId(parse_uuid(&dispatch_id_s, "dispatch_id")?),
            batch_id: batch_id_s
                .as_deref()
                .map(|s| parse_uuid(s, "batch_id").map(BatchId))
                .transpose()?,
            team_circle_id: parse_team_id(&team_id_s)?,
            direction: TeamDispatchDirection::from_db_str(&direction_s)?,
            sender_user_id: parse_user_id(&sender_user_id_s)?,
            sender_user_name,
            sender_device_id: parse_device_id(&sender_device_id_s)?,
            sender_device_name,
            recipient_user_id: parse_user_id(&recipient_user_id_s)?,
            recipient_user_name,
            recipient_device_id: parse_device_id(&recipient_device_id_s)?,
            recipient_device_name,
            status: TeamDispatchStatus::from_db_str(&status_s)?,
            note,
            total_items: total_items as u32,
            accepted_items: accepted_items as u32,
            total_bytes: total_bytes as u64,
            transferred_bytes: transferred_bytes as u64,
            aggregate_blake3: aggregate_blake3_raw
                .map(|b| bytes_to_32(b, "aggregate_blake3"))
                .transpose()?,
            error_reason,
            expires_at_ms: expires_at_ms.map(|v| v as u64),
            created_at_ms: created_at_ms as u64,
            updated_at_ms: updated_at_ms as u64,
        })
    })())
}

fn row_to_team_inbox_item(
    row: &Row<'_>,
) -> rusqlite::Result<Result<TeamInboxItemRow, StorageError>> {
    let team_item_id_s: String = row.get(0)?;
    let dispatch_id_s: String = row.get(1)?;
    let team_id_s: String = row.get(2)?;
    let sender_user_id_s: String = row.get(3)?;
    let sender_user_name: String = row.get(4)?;
    let sender_device_name: String = row.get(5)?;
    let primary_type_i: i64 = row.get(6)?;
    let title_preview: String = row.get(7)?;
    let content_hash_raw: Vec<u8> = row.get(8)?;
    let total_size_bytes: i64 = row.get(9)?;
    let marked_sensitive: bool = row.get(10)?;
    let is_read: bool = row.get(11)?;
    let is_dismissed: bool = row.get(12)?;
    let promoted_paste_id_s: Option<String> = row.get(13)?;
    let saved_file_dir: Option<String> = row.get(14)?;
    let expires_at_ms: Option<i64> = row.get(15)?;
    let received_at_ms: i64 = row.get(16)?;
    let payload_cbor: Vec<u8> = row.get(17)?;

    Ok((|| {
        let primary_type = PasteType::from_u8(primary_type_i as u8).ok_or_else(|| {
            StorageError::Corrupt(format!("invalid PasteType: {primary_type_i}"))
        })?;
        let payload: TeamItemPayload = ciborium::from_reader(payload_cbor.as_slice())
            .map_err(|e| StorageError::Cbor(e.to_string()))?;
        Ok(TeamInboxItemRow {
            team_item_id: parse_uuid(&team_item_id_s, "team_item_id")?,
            dispatch_id: DispatchId(parse_uuid(&dispatch_id_s, "dispatch_id")?),
            team_circle_id: parse_team_id(&team_id_s)?,
            sender_user_id: parse_user_id(&sender_user_id_s)?,
            sender_user_name,
            sender_device_name,
            primary_type,
            title_preview,
            content_hash: bytes_to_32(content_hash_raw, "content_hash")?,
            total_size_bytes: total_size_bytes as u64,
            marked_sensitive,
            is_read,
            is_dismissed,
            promoted_paste_id: promoted_paste_id_s
                .as_deref()
                .map(|s| parse_uuid(s, "promoted_paste_id"))
                .transpose()?,
            saved_file_dir,
            expires_at_ms: expires_at_ms.map(|v| v as u64),
            received_at_ms: received_at_ms as u64,
            payload,
        })
    })())
}

/// One damaged row must not hide every other delivery.
fn readable_inbox_rows(
    rows: impl Iterator<Item = rusqlite::Result<Result<TeamInboxItemRow, StorageError>>>,
) -> Result<Vec<TeamInboxItemRow>, StorageError> {
    let mut out = Vec::new();
    for row in rows {
        match row {
            Ok(Ok(item)) => out.push(item),
            Ok(Err(err)) => tracing::warn!("Skipped a damaged Team Inbox item: {err}"),
            Err(err @ rusqlite::Error::SqliteFailure(..)) => return Err(err.into()),
            Err(err) => tracing::warn!("Skipped a damaged Team Inbox item: {err}"),
        }
    }
    Ok(out)
}

fn extract_team_inbox_search_text(item: &TeamInboxItemRow) -> String {
    let mut parts = Vec::new();
    if !item.title_preview.trim().is_empty() {
        parts.push(item.title_preview.clone());
    }
    for rep in &item.payload.representations {
        if let Some(bytes) = &rep.inline_data {
            if let Ok(s) = std::str::from_utf8(bytes) {
                parts.push(s.to_string());
            }
        }
        if let Some(blob) = &rep.blob_ref {
            if let Some(name) = &blob.file_name {
                parts.push(name.clone());
            }
            for entry in blob.file_manifest.iter().take(16) {
                parts.push(entry.relative_path.clone());
            }
        }
    }
    if let Some(ocr) = &item.payload.ocr_text {
        parts.push(ocr.clone());
    }
    tokenize_fts_text(&parts.join(" "))
}

impl Storage {
    /// Returns a lightweight [`TeamStore`] handle backed by this [`Storage`].
    pub fn team(&self) -> TeamStore<'_> {
        TeamStore { storage: self }
    }

    // ── 1. User Identity ────────────────────────────────────────────────────────────────────────

    /// Persists the local human `UserIdentity` public profile singleton (`id = 1`).
    pub fn save_user_identity(&self, identity: &StoredUserIdentity) -> Result<(), StorageError> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO user_identity (id, user_id, display_name, avatar_seed, user_ed25519_pub, updated_at_ms)
                 VALUES (1, ?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(id) DO UPDATE SET
                    user_id = excluded.user_id,
                    display_name = excluded.display_name,
                    avatar_seed = excluded.avatar_seed,
                    user_ed25519_pub = excluded.user_ed25519_pub,
                    updated_at_ms = excluded.updated_at_ms",
                params![
                    identity.user_id.to_hex(),
                    &identity.display_name,
                    identity.avatar_seed as i64,
                    identity.user_ed25519_pub.as_slice(),
                    identity.updated_at_ms as i64,
                ],
            )?;
            Ok(())
        })
    }

    /// Loads the local human `UserIdentity` public profile if initialized.
    pub fn load_user_identity(&self) -> Result<Option<StoredUserIdentity>, StorageError> {
        self.with_conn(|conn| {
            let raw: Option<(String, String, i64, Vec<u8>, i64)> = conn
                .query_row(
                    "SELECT user_id, display_name, avatar_seed, user_ed25519_pub, updated_at_ms
                     FROM user_identity WHERE id = 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            match raw {
                Some((uid_s, display_name, avatar_seed, pub_bytes, updated_at_ms)) => {
                    Ok(Some(StoredUserIdentity {
                        user_id: parse_user_id(&uid_s)?,
                        display_name,
                        avatar_seed: avatar_seed as u32,
                        user_ed25519_pub: bytes_to_32(pub_bytes, "user_ed25519_pub")?,
                        updated_at_ms: updated_at_ms as u64,
                    }))
                }
                None => Ok(None),
            }
        })
    }

    // ── 2. Team Circles & Materialized Member Devices ──────────────────────────────────────────

    /// A separate SQLCipher transaction survives a failed roster save or wipe.
    /// A self-removal only needs the terminal status, never another copy of the key.
    pub(crate) fn stage_team_removal(
        &self,
        snapshot: &TeamCircleSnapshot,
        wipe: Option<TeamCircleStatus>,
    ) -> Result<(), StorageError> {
        let mut bytes = Vec::new();
        if wipe.is_none() {
            ciborium::into_writer(snapshot, &mut bytes)
                .map_err(|e| StorageError::Cbor(e.to_string()))?;
        }
        self.with_conn(|db| {
            db.execute(
                "INSERT OR REPLACE INTO team_pending_removals(team_circle_id,snapshot_cbor,wipe_status)
                 VALUES (?1,?2,?3)",
                params![snapshot.latest_epoch.body.team_circle_id.to_hex(),
                        wipe.is_none().then_some(bytes), wipe.map(TeamCircleStatus::as_str)],
            )?;
            Ok(())
        })
    }

    pub(crate) fn pending_team_removals(
        &self,
    ) -> Result<Vec<(TeamCircleId, PendingTeamRemoval)>, StorageError> {
        self.with_conn(|db| {
            let mut stmt = db.prepare(
                "SELECT team_circle_id,snapshot_cbor,wipe_status FROM team_pending_removals",
            )?;
            let mut rows = stmt.query([])?;
            let mut pending = Vec::new();
            while let Some(row) = rows.next()? {
                let tid = parse_team_id(&row.get::<_, String>(0)?)?;
                let change = if let Some(status) = row.get::<_, Option<String>>(2)? {
                    PendingTeamRemoval::Wipe(TeamCircleStatus::from_db_str(&status)?)
                } else {
                    let bytes: Vec<u8> = row.get(1)?;
                    let snapshot: TeamCircleSnapshot = ciborium::from_reader(bytes.as_slice())
                        .map_err(|e| StorageError::Cbor(e.to_string()))?;
                    if snapshot.latest_epoch.body.team_circle_id != tid {
                        return Err(StorageError::Corrupt("Mismatched Team removal".into()));
                    }
                    PendingTeamRemoval::Replace(Box::new(snapshot))
                };
                pending.push((tid, change));
            }
            Ok(pending)
        })
    }

    /// Atomically persists a verified `TeamCircleSnapshot` and materializes its active
    /// `User -> Devices` roster into `team_member_devices`, preserving per-sender `auto_accept_sender`
    /// toggles and `last_seen_ms` timestamps across epoch updates.
    pub fn save_team_circle_snapshot(
        &self,
        snapshot: &TeamCircleSnapshot,
        local_role: TeamRole,
    ) -> Result<(), StorageError> {
        self.save_team_snapshot(snapshot, local_role, false, None)
    }

    /// An explicit, verified join may reactivate a previously left circle.
    /// Ordinary epoch updates must never restore access or reset preferences.
    pub(crate) fn install_team_snapshot(
        &self,
        snapshot: &TeamCircleSnapshot,
        local_role: TeamRole,
        request: Option<Uuid>,
    ) -> Result<(), StorageError> {
        self.save_team_snapshot(snapshot, local_role, true, request)
    }

    fn save_team_snapshot(
        &self,
        snapshot: &TeamCircleSnapshot,
        local_role: TeamRole,
        install: bool,
        request: Option<Uuid>,
    ) -> Result<(), StorageError> {
        let mut snapshot_cbor = Vec::new();
        ciborium::into_writer(snapshot, &mut snapshot_cbor)
            .map_err(|e| StorageError::Cbor(e.to_string()))?;

        let body = &snapshot.latest_epoch.body;
        let policy = &body.policy;
        let tid_hex = body.team_circle_id.to_hex();
        let status = if body.dissolved {
            TeamCircleStatus::Dissolved
        } else {
            TeamCircleStatus::Active
        };
        let created_at_ms = snapshot
            .epoch_chain
            .first()
            .map(|e| e.body.timestamp_ms)
            .unwrap_or(body.timestamp_ms);
        let updated_at_ms = body.timestamp_ms;

        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            if install {
                tx.execute("DELETE FROM team_farewells WHERE team_circle_id = ?1", [&tid_hex])?;
            }
            tx.execute(
                "INSERT INTO team_circles (
                    team_circle_id, name, monogram, local_role, ttl_mode, expires_at_ms,
                    join_policy, lan_only, allow_mesh_vpn, auto_accept_policy,
                    epoch, status, snapshot_cbor, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'ask_every_time', ?10, ?11, ?12, ?13, ?14)
                 ON CONFLICT(team_circle_id) DO UPDATE SET
                    name = excluded.name,
                    monogram = excluded.monogram,
                    local_role = excluded.local_role,
                    ttl_mode = excluded.ttl_mode,
                    expires_at_ms = excluded.expires_at_ms,
                    join_policy = excluded.join_policy,
                    lan_only = excluded.lan_only,
                    allow_mesh_vpn = excluded.allow_mesh_vpn,
                    auto_accept_policy = CASE WHEN ?15 THEN 'ask_every_time' ELSE team_circles.auto_accept_policy END,
                    epoch = excluded.epoch,
                    status = CASE
                        WHEN ?15 OR excluded.status = 'dissolved' THEN excluded.status
                        ELSE team_circles.status
                    END,
                    snapshot_cbor = excluded.snapshot_cbor,
                    updated_at_ms = excluded.updated_at_ms",
                params![
                    &tid_hex,
                    &policy.name,
                    &policy.monogram,
                    role_to_i64(local_role),
                    ttl_mode_to_str(policy.ttl_mode),
                    policy.expires_at_ms.map(|v| v as i64),
                    join_policy_to_str(policy.join_policy),
                    policy.lan_only as i64,
                    policy.allow_mesh_vpn as i64,
                    body.epoch as i64,
                    status.as_str(),
                    snapshot_cbor,
                    created_at_ms as i64,
                    updated_at_ms as i64,
                    install,
                ],
            )?;

            // A resumed client can identify exactly which request installed a
            // membership even if it missed the reply or the engine restarted.
            if let Some(id) = request {
                tx.execute(
                    "INSERT INTO kv_config (key,value) VALUES ('team/last_join',?1)
                     ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    [format!("{id}:{tid_hex}")],
                )?;
            } else if install {
                tx.execute("DELETE FROM kv_config WHERE key='team/last_join' AND value LIKE ?1",
                    [format!("%:{tid_hex}")])?;
            }

            // Preserve existing per-sender auto_accept_sender & per-device last_seen_ms
            let mut prev_user_auto: HashMap<String, bool> = HashMap::new();
            let mut prev_device_seen: HashMap<String, Option<i64>> = HashMap::new();
            let mut routes = HashMap::new();
            {
                let mut stmt = tx.prepare(
                    "SELECT user_id, device_id, auto_accept_sender != 0, last_seen_ms,
                            ed25519_pub, last_team_endpoint
                     FROM team_member_devices WHERE team_circle_id = ?1",
                )?;
                let rows = stmt.query_map(params![&tid_hex], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, bool>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                        r.get::<_, Vec<u8>>(4)?,
                        r.get::<_, Option<String>>(5)?,
                    ))
                })?;
                for row in rows {
                    let (uid, did, auto_acc, seen, key, endpoint) = row?;
                    // Never transfer a prior address across a new admission,
                    // device key change, user reassignment or roster removal.
                    if !install {
                        if let Some(endpoint) = endpoint {
                            routes.insert((uid.clone(), did.clone(), key), endpoint);
                        }
                    }
                    if auto_acc {
                        prev_user_auto.insert(uid, true);
                    }
                    prev_device_seen.insert(did, seen);
                }
            }

            tx.execute(
                "DELETE FROM team_member_devices WHERE team_circle_id = ?1",
                params![&tid_hex],
            )?;

            if !body.dissolved {
                let mut stmt = tx.prepare(
                    "INSERT INTO team_member_devices (
                        team_circle_id, user_id, user_display_name, avatar_seed, user_role,
                        device_id, device_name, platform, ed25519_pub, auto_accept_sender, last_seen_ms,
                        last_team_endpoint
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                )?;
                for user in &body.users {
                    let uid_hex = user.profile.user_id.to_hex();
                    let auto_acc = prev_user_auto.get(&uid_hex).copied().unwrap_or(false);
                    for dev in &user.devices {
                        let did_hex = dev.profile.device_id.to_hex();
                        let last_seen = prev_device_seen.get(&did_hex).copied().flatten();
                        stmt.execute(params![
                            &tid_hex,
                            &uid_hex,
                            &user.profile.display_name,
                            user.profile.avatar_seed as i64,
                            role_to_i64(user.role),
                            &did_hex,
                            &dev.profile.device_name,
                            platform_as_u8(dev.profile.platform) as i64,
                            dev.profile.ed25519_pub.as_slice(),
                            auto_acc as i64,
                            last_seen,
                            routes.get(&(uid_hex.clone(), did_hex.clone(), dev.profile.ed25519_pub.to_vec())),
                        ])?;
                    }
                }
            }

            // Replacing the roster and invalidating capabilities are one commit.
            // This covers signed departures and a competing admission chain, too.
            tx.execute(
                "UPDATE team_dispatches AS d
                 SET status='cancelled', error_reason='device_revoked', updated_at_ms=?2
                 WHERE d.team_circle_id=?1
                   AND d.status IN ('queued_offline','offering','awaiting_consent','streaming')
                   AND NOT EXISTS (
                       SELECT 1 FROM team_member_devices m WHERE m.team_circle_id=d.team_circle_id
                         AND m.device_id=CASE d.direction WHEN 'outgoing' THEN d.recipient_device_id
                                              ELSE d.sender_device_id END
                         AND m.user_id=CASE d.direction WHEN 'outgoing' THEN d.recipient_user_id
                                            ELSE d.sender_user_id END
                   )",
                params![&tid_hex, updated_at_ms as i64],
            )?;
            tx.execute("DELETE FROM team_pending_removals WHERE team_circle_id=?1", [&tid_hex])?;
            tx.commit()?;
            Ok(())
        })
    }

    /// Loads the stored `TeamCircleSnapshot` for `team_circle_id` (`None` if absent or wiped).
    pub fn load_team_circle_snapshot(
        &self,
        team_circle_id: TeamCircleId,
    ) -> Result<Option<TeamCircleSnapshot>, StorageError> {
        self.with_conn(|conn| {
            let raw: Option<Vec<u8>> = conn
                .query_row(
                    "SELECT snapshot_cbor FROM team_circles WHERE team_circle_id = ?1",
                    params![team_circle_id.to_hex()],
                    |r| r.get(0),
                )
                .optional()?;
            match raw {
                Some(bytes) if !bytes.is_empty() => Ok(Some(
                    ciborium::from_reader(bytes.as_slice())
                        .map_err(|e| StorageError::Cbor(e.to_string()))?,
                )),
                _ => Ok(None),
            }
        })
    }

    /// Lists locally tracked Team Circles (either only `'active'` or all statuses).
    pub fn list_team_circles(&self, active_only: bool) -> Result<Vec<TeamCircleRecord>, StorageError> {
        self.with_conn(|conn| {
            let sql = if active_only {
                "SELECT team_circle_id, name, monogram, local_role, ttl_mode, expires_at_ms,
                        join_policy, lan_only, allow_mesh_vpn, auto_accept_policy,
                        epoch, status, created_at_ms, updated_at_ms
                 FROM team_circles
                 WHERE status = 'active'
                 ORDER BY updated_at_ms DESC, team_circle_id ASC"
            } else {
                "SELECT team_circle_id, name, monogram, local_role, ttl_mode, expires_at_ms,
                        join_policy, lan_only, allow_mesh_vpn, auto_accept_policy,
                        epoch, status, created_at_ms, updated_at_ms
                 FROM team_circles
                 ORDER BY updated_at_ms DESC, team_circle_id ASC"
            };
            let mut stmt = conn.prepare(sql)?;
            let rows = stmt.query_map([], row_to_team_circle_record)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row??);
            }
            Ok(out)
        })
    }

    pub fn set_team_circle_status(
        &self,
        team_circle_id: TeamCircleId,
        status: TeamCircleStatus,
        updated_at_ms: u64,
    ) -> Result<bool, StorageError> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE team_circles SET status = ?2, updated_at_ms = ?3 WHERE team_circle_id = ?1",
                params![
                    team_circle_id.to_hex(),
                    status.as_str(),
                    updated_at_ms as i64
                ],
            )?;
            Ok(changed > 0)
        })
    }

    pub fn set_team_auto_accept_policy(
        &self,
        team_circle_id: TeamCircleId,
        policy: TeamAutoAcceptPolicy,
        updated_at_ms: u64,
    ) -> Result<bool, StorageError> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE team_circles SET auto_accept_policy = ?2, updated_at_ms = ?3
                 WHERE team_circle_id = ?1",
                params![
                    team_circle_id.to_hex(),
                    auto_accept_to_str(policy),
                    updated_at_ms as i64
                ],
            )?;
            Ok(changed > 0)
        })
    }

    /// Toggles per-sender `"Auto-accept from <User>"` across all bound devices of `sender_user_id`.
    pub fn set_team_sender_auto_accept(
        &self,
        team_circle_id: TeamCircleId,
        sender_user_id: UserId,
        auto_accept: bool,
    ) -> Result<usize, StorageError> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE team_member_devices SET auto_accept_sender = ?3
                 WHERE team_circle_id = ?1 AND user_id = ?2",
                params![
                    team_circle_id.to_hex(),
                    sender_user_id.to_hex(),
                    auto_accept as i64
                ],
            )?;
            Ok(changed)
        })
    }

    // Only an authenticated Team hello may populate this hint. Keeping it
    // on the member row makes revocation and circle cleanup remove it too.
    pub(crate) fn save_team_endpoint(
        &self, tid: TeamCircleId, peer: DeviceId, key: &[u8; 32], addr: std::net::SocketAddr,
    ) -> Result<(), StorageError> {
        self.with_conn(|db| {
            db.execute(
                "UPDATE team_member_devices SET last_team_endpoint=?4
                 WHERE team_circle_id=?1 AND device_id=?2 AND ed25519_pub=?3
                   AND last_team_endpoint IS NOT ?4",
                params![tid.to_hex(), peer.to_hex(), key.as_slice(), addr.to_string()],
            )?;
            Ok(())
        })
    }

    pub(crate) fn team_endpoint(
        &self, tid: TeamCircleId, peer: DeviceId, key: &[u8; 32],
    ) -> Result<Option<std::net::SocketAddr>, StorageError> {
        self.with_conn(|db| {
            let addr: Option<String> = db.query_row(
                "SELECT last_team_endpoint FROM team_member_devices
                 WHERE team_circle_id=?1 AND device_id=?2 AND ed25519_pub=?3
                   AND last_team_endpoint IS NOT NULL",
                params![tid.to_hex(), peer.to_hex(), key.as_slice()],
                |r| r.get(0),
            ).optional()?;
            Ok(addr.and_then(|value| value.parse().ok()))
        })
    }

    pub fn list_team_member_devices(
        &self,
        team_circle_id: TeamCircleId,
    ) -> Result<Vec<TeamMemberDeviceRow>, StorageError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT team_circle_id, user_id, user_display_name, avatar_seed, user_role,
                        device_id, device_name, platform, ed25519_pub, auto_accept_sender != 0, last_seen_ms
                 FROM team_member_devices
                 WHERE team_circle_id = ?1
                 ORDER BY user_role ASC, user_display_name ASC, device_id ASC",
            )?;
            let rows = stmt.query_map(params![team_circle_id.to_hex()], |row| {
                let tid_s: String = row.get(0)?;
                let uid_s: String = row.get(1)?;
                let user_display_name: String = row.get(2)?;
                let avatar_seed: i64 = row.get(3)?;
                let user_role_i: i64 = row.get(4)?;
                let did_s: String = row.get(5)?;
                let device_name: String = row.get(6)?;
                let platform_i: i64 = row.get(7)?;
                let pub_raw: Vec<u8> = row.get(8)?;
                let auto_accept_sender: bool = row.get(9)?;
                let last_seen_ms: Option<i64> = row.get(10)?;
                Ok((|| -> Result<TeamMemberDeviceRow, StorageError> {
                    let platform = platform_from_u8(platform_i as u8).ok_or_else(|| {
                        StorageError::Corrupt(format!("invalid PlatformKind: {platform_i}"))
                    })?;
                    Ok(TeamMemberDeviceRow {
                        team_circle_id: parse_team_id(&tid_s)?,
                        user_id: parse_user_id(&uid_s)?,
                        user_display_name,
                        avatar_seed: avatar_seed as u32,
                        user_role: role_from_i64(user_role_i)?,
                        device_id: parse_device_id(&did_s)?,
                        device_name,
                        platform,
                        ed25519_pub: bytes_to_32(pub_raw, "ed25519_pub")?,
                        auto_accept_sender,
                        last_seen_ms: last_seen_ms.map(|v| v as u64),
                    })
                })())
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row??);
            }
            Ok(out)
        })
    }

    /// Wipes `snapshot_cbor` (zeroizing stored `team_secret_epoch_key`), removes member roster rows,
    /// cancels non-terminal outgoing dispatches, and purges unpromoted `team_inbox_items` for the
    /// circle while preserving any items already promoted into Personal `paste_items`.
    pub fn wipe_team_circle_credentials(
        &self,
        team_circle_id: TeamCircleId,
        new_status: TeamCircleStatus,
        updated_at_ms: u64,
    ) -> Result<bool, StorageError> {
        let tid_hex = team_circle_id.to_hex();
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let changed = tx.execute(
                "UPDATE team_circles
                 SET status = ?2, snapshot_cbor = x'', updated_at_ms = ?3
                 WHERE team_circle_id = ?1",
                params![&tid_hex, new_status.as_str(), updated_at_ms as i64],
            )?;
            if changed == 0 {
                return Ok(false);
            }
            tx.execute("DELETE FROM kv_config WHERE key='team/last_join' AND value LIKE ?1",
                [format!("%:{tid_hex}")])?;
            tx.execute(
                "DELETE FROM team_member_devices WHERE team_circle_id = ?1",
                params![&tid_hex],
            )?;
            tx.execute(
                "UPDATE team_dispatches
                 SET status = 'cancelled',
                     error_reason = COALESCE(error_reason, ?2),
                     updated_at_ms = ?3
                 WHERE team_circle_id = ?1
                   AND direction = 'outgoing'
                   AND status IN ('queued_offline', 'offering', 'awaiting_consent', 'streaming')",
                params![&tid_hex, new_status.as_str(), updated_at_ms as i64],
            )?;
            tx.execute(
                "DELETE FROM team_inbox_fts
                 WHERE team_item_id IN (
                     SELECT team_item_id FROM team_inbox_items
                     WHERE team_circle_id = ?1 AND promoted_paste_id IS NULL
                 )",
                params![&tid_hex],
            )?;
            tx.execute(
                "DELETE FROM team_inbox_items
                 WHERE team_circle_id = ?1 AND promoted_paste_id IS NULL",
                params![&tid_hex],
            )?;
            tx.execute("DELETE FROM team_pending_removals WHERE team_circle_id=?1", [&tid_hex])?;
            tx.execute("DELETE FROM team_early_cancellations WHERE team_circle_id=?1", [&tid_hex])?;
            tx.commit()?;
            Ok(true)
        })
    }

    // ── 3. Split-Route Batches, Dispatches & Item Capability Grants ────────────────────────────

    pub fn create_dispatch_batch(&self, batch: &TeamDispatchBatchRow) -> Result<(), StorageError> {
        self.with_conn(|conn| Self::insert_dispatch_batch_in(conn, batch))
    }

    /// Stores a batch and all of its recipients, or nothing at all.
    pub(crate) fn insert_dispatch_plan(
        &self,
        batch: &TeamDispatchBatchRow,
        dispatches: &[NewTeamDispatch],
        review: Option<(&HashMap<Uuid, SpaceId>, SpaceId)>,
    ) -> Result<(), StorageError> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            Self::insert_dispatch_batch_in(&tx, batch)?;
            for new in dispatches {
                Self::insert_bound_dispatch_in(&tx, &new.row, &new.items, review, &new.bindings)?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    fn insert_dispatch_batch_in(conn: &Connection, batch: &TeamDispatchBatchRow) -> Result<(), StorageError> {
            conn.execute(
                "INSERT INTO team_dispatch_batches (
                    batch_id, team_circle_id, total_unique_items,
                    total_recipients, total_target_devices, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    batch.batch_id.0.to_string(),
                    batch.team_circle_id.to_hex(),
                    batch.total_unique_items as i64,
                    batch.total_recipients as i64,
                    batch.total_target_devices as i64,
                    batch.created_at_ms as i64,
                ],
            )?;
            Ok(())
    }

    fn insert_team_dispatch_in(
        conn: &Connection,
        dispatch: &TeamDispatchRow,
    ) -> Result<(), StorageError> {
        conn.execute(
            "INSERT INTO team_dispatches (
                dispatch_id, batch_id, team_circle_id, direction,
                sender_user_id, sender_user_name, sender_device_id, sender_device_name,
                recipient_user_id, recipient_user_name, recipient_device_id, recipient_device_name,
                status, note, total_items, accepted_items, total_bytes, transferred_bytes,
                aggregate_blake3, error_reason, expires_at_ms, created_at_ms, updated_at_ms,
                last_attempt_ms
             ) VALUES (
                ?1, ?2, ?3, ?4,
                ?5, ?6, ?7, ?8,
                ?9, ?10, ?11, ?12,
                ?13, ?14, ?15, ?16, ?17, ?18,
                ?19, ?20, ?21, ?22, ?23,
                0
             )",
            params![
                dispatch.dispatch_id.0.to_string(),
                dispatch.batch_id.map(|b| b.0.to_string()),
                dispatch.team_circle_id.to_hex(),
                dispatch.direction.as_str(),
                dispatch.sender_user_id.to_hex(),
                &dispatch.sender_user_name,
                dispatch.sender_device_id.to_hex(),
                &dispatch.sender_device_name,
                dispatch.recipient_user_id.to_hex(),
                &dispatch.recipient_user_name,
                dispatch.recipient_device_id.to_hex(),
                &dispatch.recipient_device_name,
                dispatch.status.as_str(),
                dispatch.note.as_deref(),
                dispatch.total_items as i64,
                dispatch.accepted_items as i64,
                dispatch.total_bytes as i64,
                dispatch.transferred_bytes as i64,
                dispatch.aggregate_blake3.as_ref().map(|h| h.as_slice()),
                dispatch.error_reason.as_deref(),
                dispatch.expires_at_ms.map(|v| v as i64),
                dispatch.created_at_ms as i64,
                dispatch.updated_at_ms as i64,
            ],
        )?;
        Ok(())
    }

    fn insert_dispatch_manifest_in(
        tx: &rusqlite::Transaction<'_>,
        items: &[TeamDispatchItemRow],
        review: Option<(&HashMap<Uuid, SpaceId>, SpaceId)>,
    ) -> Result<(), StorageError> {
        let mut stmt = tx.prepare(
            "INSERT INTO team_dispatch_items (
                dispatch_id, item_index, team_item_id, source_paste_id,
                primary_type, title_preview, content_hash, blob_hash,
                total_size_bytes, sender_overridden_secret, decision,
                verified_blake3, summary_cbor
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        )?;
        for item in items {
            item.summary
                .validate_file_paths()
                .map_err(StorageError::UnsafePath)?;
            let mut summary_cbor = Vec::new();
            ciborium::into_writer(&item.summary, &mut summary_cbor)
                .map_err(|e| StorageError::Cbor(e.to_string()))?;
            stmt.execute(params![
                item.dispatch_id.0.to_string(),
                item.item_index as i64,
                item.team_item_id.to_string(),
                item.source_paste_id.map(|id| id.to_string()),
                item.primary_type.as_u8() as i64,
                &item.title_preview,
                item.content_hash.as_slice(),
                item.blob_hash.as_ref().map(|h| h.as_slice()),
                item.total_size_bytes as i64,
                item.sender_overridden_secret as i64,
                item.decision.as_str(),
                item.verified_blake3.as_ref().map(|h| h.as_slice()),
                summary_cbor,
            ])?;
            if let Some((spaces, target)) = review {
                let source = item
                    .source_paste_id
                    .and_then(|id| spaces.get(&id))
                    .ok_or_else(|| StorageError::Corrupt("Missing reviewed Space".into()))?;
                tx.execute(
                    "INSERT INTO team_dispatch_spaces
                     (dispatch_id, item_index, source_space, target_space) VALUES (?1, ?2, ?3, ?4)",
                    params![
                        item.dispatch_id.0.to_string(),
                        item.item_index,
                        source.as_u8(),
                        target.as_u8()
                    ],
                )?;
            }
        }
        Ok(())
    }

    pub fn insert_team_dispatch(&self, dispatch: &TeamDispatchRow) -> Result<(), StorageError> {
        self.with_conn(|conn| Self::insert_team_dispatch_in(conn, dispatch))
    }

    pub fn insert_team_dispatch_items(
        &self,
        items: &[TeamDispatchItemRow],
    ) -> Result<(), StorageError> {
        self.insert_dispatch_manifest(items, None)
    }

    pub(crate) fn insert_dispatch_manifest(
        &self,
        items: &[TeamDispatchItemRow],
        review: Option<(&HashMap<Uuid, SpaceId>, SpaceId)>,
    ) -> Result<(), StorageError> {
        if items.is_empty() {
            return Ok(());
        }
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            Self::insert_dispatch_manifest_in(&tx, items, review)?;
            tx.commit()?;
            Ok(())
        })
    }

    /// Atomically inserts a `team_dispatches` row and all of its `team_dispatch_items`
    /// (plus optional local Space review rows) inside ONE SQLite transaction so a
    /// mid-write crash/suspend or item validation error can NEVER leave an orphan
    /// `team_dispatches` row without items.
    pub fn insert_team_dispatch_with_items(
        &self,
        dispatch: &TeamDispatchRow,
        items: &[TeamDispatchItemRow],
        review: Option<(&HashMap<Uuid, SpaceId>, SpaceId)>,
    ) -> Result<(), StorageError> {
        self.insert_bound_dispatch(dispatch, items, review, &[])
    }

    pub(crate) fn insert_bound_dispatch(
        &self,
        dispatch: &TeamDispatchRow,
        items: &[TeamDispatchItemRow],
        review: Option<(&HashMap<Uuid, SpaceId>, SpaceId)>,
        bindings: &[[u8; 32]],
    ) -> Result<(), StorageError> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            Self::insert_bound_dispatch_in(&tx, dispatch, items, review, bindings)?;
            tx.commit()?;
            Ok(())
        })
    }

    fn insert_bound_dispatch_in(
        tx: &rusqlite::Transaction<'_>,
        dispatch: &TeamDispatchRow,
        items: &[TeamDispatchItemRow],
        review: Option<(&HashMap<Uuid, SpaceId>, SpaceId)>,
        bindings: &[[u8; 32]],
    ) -> Result<(), StorageError> {
        if !bindings.is_empty() && bindings.len() != items.len() {
            return Err(StorageError::Corrupt("Incomplete Team payload binding".into()));
        }
        if items.is_empty() {
            return Err(StorageError::Corrupt(
                "team dispatch requires at least one item".into(),
            ));
        }
        Self::insert_team_dispatch_in(tx, dispatch)?;
        Self::insert_dispatch_manifest_in(tx, items, review)?;
        for (item, digest) in items.iter().zip(bindings) {
            tx.execute(
                "INSERT INTO team_dispatch_payloads(dispatch_id,item_index,digest) VALUES (?1,?2,?3)",
                params![dispatch.dispatch_id.0.to_string(), item.item_index, digest.as_slice()],
            )?;
        }
        Ok(())
    }

    /// The latest batches this device sent, newest first.
    pub(crate) fn recent_team_batches(
        &self,
        since_ms: u64,
        limit: u32,
    ) -> Result<Vec<BatchId>, StorageError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT batch_id FROM team_dispatch_batches WHERE created_at_ms >= ?1
                 ORDER BY created_at_ms DESC LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![since_ms as i64, limit], |r| r.get::<_, String>(0))?;
            rows.map(|raw| Ok(BatchId(parse_uuid(&raw?, "batch_id")?))).collect()
        })
    }

    /// Persist the automatic choice with the offer itself. A crash cannot
    /// leave an acknowledged automatic offer without a response to retry.
    pub(crate) fn insert_auto_accepted_offer(
        &self,
        dispatch: &TeamDispatchRow,
        items: &[TeamDispatchItemRow],
    ) -> Result<(), StorageError> {
        if dispatch.direction != TeamDispatchDirection::Incoming
            || items.is_empty()
            || items.iter().any(|i| i.summary.marked_sensitive)
        {
            return Err(StorageError::Corrupt("invalid automatic Team offer".into()));
        }
        let mut row = dispatch.clone();
        row.status = TeamDispatchStatus::Streaming;
        let encoded = serde_json::to_string(&TeamConsentDecision::AcceptAll)
            .map_err(|e| StorageError::Corrupt(e.to_string()))?;
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            Self::insert_team_dispatch_in(&tx, &row)?;
            Self::insert_dispatch_manifest_in(&tx, items, None)?;
            tx.execute(
                "INSERT INTO team_dispatch_consents(dispatch_id,decision,automatic,delivered)
                 VALUES (?1,?2,1,0)",
                params![row.dispatch_id.0.to_string(), encoded],
            )?;
            tx.commit()?;
            Ok(())
        })
    }

    /// Claim a pending offer exactly once, including its original selection and
    /// optional future trust setting. No network I/O occurs inside the transaction.
    pub(crate) fn decide_team_offer(
        &self,
        id: DispatchId,
        decision: &TeamConsentDecision,
        trust_sender: bool,
        now: u64,
    ) -> Result<bool, StorageError> {
        let encoded =
            serde_json::to_string(decision).map_err(|e| StorageError::Corrupt(e.to_string()))?;
        let (status, reason) = match decision {
            TeamConsentDecision::Declined { reason } => ("declined", reason.as_deref()),
            _ => ("streaming", None),
        };
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let key = id.0.to_string();
            if tx.execute(
                "UPDATE team_dispatches SET status = ?2, error_reason = ?3, updated_at_ms = ?4
                 WHERE dispatch_id = ?1 AND direction = 'incoming' AND status = 'awaiting_consent'
                   AND (expires_at_ms IS NULL OR expires_at_ms > ?4)",
                params![key, status, reason, now as i64],
            )? != 1 {
                return Ok(false);
            }
            tx.execute(
                "INSERT INTO team_dispatch_consents(dispatch_id,decision,automatic,delivered)
                 VALUES (?1,?2,0,0)",
                params![key, encoded],
            )?;
            if trust_sender && status == "streaming" {
                tx.execute(
                    "UPDATE team_member_devices SET auto_accept_sender=1
                     WHERE (team_circle_id,user_id) IN
                        (SELECT team_circle_id,sender_user_id FROM team_dispatches WHERE dispatch_id=?1)",
                    [&key],
                )?;
            }
            tx.commit()?;
            Ok(true)
        })
    }

    pub(crate) fn team_consent(
        &self,
        id: DispatchId,
    ) -> Result<Option<(TeamConsentDecision, bool)>, StorageError> {
        self.with_conn(|conn| {
            let row: Option<(String, bool)> = conn
                .query_row(
                    "SELECT decision, automatic FROM team_dispatch_consents WHERE dispatch_id=?1",
                    [id.0.to_string()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            row.map(|(encoded, automatic)| {
                let decision = serde_json::from_str(&encoded)
                    .map_err(|e| StorageError::Corrupt(e.to_string()))?;
                Ok((decision, automatic))
            })
            .transpose()
        })
    }

    pub(crate) fn record_peer_consent(
        &self,
        id: DispatchId,
        team: TeamCircleId,
        peer: DeviceId,
        decision: &TeamConsentDecision,
        now: u64,
    ) -> Result<PeerConsentOutcome, StorageError> {
        let encoded =
            serde_json::to_string(decision).map_err(|e| StorageError::Corrupt(e.to_string()))?;
        self.with_conn(|conn| {
            let changed = conn.execute(
                "INSERT INTO team_dispatch_consents(dispatch_id,decision,automatic,delivered)
                 SELECT dispatch_id,?4,0,1 FROM team_dispatches
                 WHERE dispatch_id=?1 AND team_circle_id=?2 AND recipient_device_id=?3
                   AND direction='outgoing' AND status IN ('offering','queued_offline','awaiting_consent')
                   AND (expires_at_ms IS NULL OR expires_at_ms > ?5)
                 ON CONFLICT(dispatch_id) DO NOTHING",
                params![id.0.to_string(), team.to_hex(), peer.to_hex(), encoded, now as i64],
            )?;
            if changed == 1 {
                return Ok(PeerConsentOutcome::Recorded);
            }
            // A matching recipient can stop its outbox on a terminal result.
            // Conflicting decisions and transient DB errors must never imply success.
            let closed: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM team_dispatches
                 WHERE dispatch_id=?1 AND team_circle_id=?2 AND recipient_device_id=?3
                   AND direction='outgoing' AND (status IN ('cancelled','expired','failed')
                     OR (expires_at_ms IS NOT NULL AND expires_at_ms <= ?4)))",
                params![id.0.to_string(), team.to_hex(), peer.to_hex(), now as i64],
                |r| r.get(0),
            )?;
            if closed {
                return Ok(PeerConsentOutcome::Closed);
            }
            // Only an identical, already durable decision can safely receive
            // a duplicate FIN. A wrong peer, conflict or stale row must not
            // cause the receiver to clear its pending response.
            let same: bool = conn.query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM team_dispatch_consents c
                    JOIN team_dispatches d ON d.dispatch_id = c.dispatch_id
                    WHERE d.dispatch_id = ?1 AND d.team_circle_id = ?2
                      AND d.recipient_device_id = ?3 AND d.direction = 'outgoing'
                      AND c.decision = ?4
                )",
                params![id.0.to_string(), team.to_hex(), peer.to_hex(), encoded],
                |r| r.get(0),
            )?;
            Ok(if same {
                PeerConsentOutcome::Duplicate
            } else {
                PeerConsentOutcome::Rejected
            })
        })
    }

    /// Never manufacture a binding from current history for an earlier offer.
    /// Keep acknowledged decisions for decline or saved receipt reconciliation.
    pub(crate) fn retire_unbound_team_offers(&self, sender: DeviceId, now: u64) -> Result<(), StorageError> {
        self.with_conn(|db| {
            db.execute(
                "UPDATE team_dispatches AS d SET status='failed', updated_at_ms=?2,
                     error_reason='Offer predates this upgrade. Review and send again.'
                 WHERE d.direction='outgoing' AND d.sender_device_id=?1
                   AND d.status IN ('offering','queued_offline','awaiting_consent')
                   AND (d.expires_at_ms IS NULL OR d.expires_at_ms > ?2)
                   AND NOT EXISTS (SELECT 1 FROM team_dispatch_consents c WHERE c.dispatch_id=d.dispatch_id)
                   AND NOT EXISTS (SELECT 1 FROM team_dispatch_payloads p WHERE p.dispatch_id=d.dispatch_id)",
                params![sender.to_hex(), now as i64],
            )?;
            Ok(())
        })
    }

    pub(crate) fn remember_early_team_cancel(
        &self, team: TeamCircleId, sender: DeviceId, id: DispatchId,
    ) -> Result<(), StorageError> {
        self.with_conn(|db| {
            db.execute(
                "INSERT OR IGNORE INTO team_early_cancellations(team_circle_id,sender_device_id,dispatch_id)
                 VALUES (?1,?2,?3)",
                params![team.to_hex(), sender.to_hex(), id.0.to_string()],
            )?;
            Ok(())
        })
    }

    pub(crate) fn team_offer_already_cancelled(
        &self, team: TeamCircleId, sender: DeviceId, id: DispatchId,
    ) -> Result<bool, StorageError> {
        self.with_conn(|db| {
            Ok(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM team_early_cancellations
                 WHERE team_circle_id=?1 AND sender_device_id=?2 AND dispatch_id=?3)",
                params![team.to_hex(), sender.to_hex(), id.0.to_string()], |r| r.get(0),
            )?)
        })
    }

    // Only pre-deadline evidence can enter this journal. Its presence
    // permits local accounting after expiry, never a new grant or transfer.
    pub(crate) fn remember_team_receipt(
        &self, id: DispatchId, aggregate: &[u8; 32], verified_at_ms: u64,
    ) -> Result<bool, StorageError> {
        self.with_conn(|db| {
            Ok(db.execute(
                "INSERT INTO team_pending_receipts(dispatch_id,aggregate_blake3,verified_at_ms)
                 SELECT dispatch_id,?2,?3 FROM team_dispatches WHERE dispatch_id=?1
                   AND (expires_at_ms IS NULL OR expires_at_ms > ?3)
                   AND direction='outgoing' AND accepted_items > 0
                   AND status IN ('streaming','queued_offline','awaiting_consent')
                 ON CONFLICT(dispatch_id) DO UPDATE SET aggregate_blake3=excluded.aggregate_blake3
                 WHERE team_pending_receipts.aggregate_blake3=excluded.aggregate_blake3",
                params![id.0.to_string(), aggregate.as_slice(), verified_at_ms as i64],
            )? == 1)
        })
    }

    pub(crate) fn pending_team_receipt(
        &self, id: DispatchId,
    ) -> Result<Option<[u8; 32]>, StorageError> {
        self.with_conn(|db| {
            Ok(db.query_row(
                "SELECT aggregate_blake3 FROM team_pending_receipts WHERE dispatch_id=?1",
                [id.0.to_string()], |r| r.get(0),
            ).optional()?)
        })
    }

    pub(crate) fn pending_team_closures(
        &self, target: Option<(DeviceId, TeamCircleId)>, now: u64,
    ) -> Result<Vec<(DispatchId, DeviceId)>, StorageError> {
        self.with_conn(|db| {
            let mut stmt = db.prepare(
                "SELECT d.dispatch_id,d.recipient_device_id FROM team_dispatch_closures c
                 JOIN team_dispatches d USING(dispatch_id)
                 JOIN team_member_devices m ON m.team_circle_id=d.team_circle_id
                    AND m.device_id=d.recipient_device_id AND m.user_id=d.recipient_user_id
                 WHERE d.status IN ('failed','cancelled') AND d.direction='outgoing'
                    AND (d.expires_at_ms IS NULL OR d.expires_at_ms>?1)
                    AND (?2 IS NULL OR (d.recipient_device_id=?2 AND d.team_circle_id=?3))
                 ORDER BY ROW_NUMBER() OVER (PARTITION BY d.recipient_device_id ORDER BY c.attempted_ms,d.dispatch_id),
                    c.attempted_ms,d.dispatch_id LIMIT 64",
            )?;
            let mut rows = stmt.query(params![now as i64, target.map(|t| t.0.to_hex()), target.map(|t| t.1.to_hex())])?;
            let mut result = Vec::new();
            while let Some(row) = rows.next()? {
                let id = parse_uuid(&row.get::<_, String>(0)?, "dispatch_id")?;
                result.push((DispatchId(id), parse_device_id(&row.get::<_, String>(1)?)?));
            }
            Ok(result)
        })
    }

    pub(crate) fn record_team_closure_attempt(&self, id: DispatchId, now: u64) -> Result<bool, StorageError> {
        self.with_conn(|db| {
            Ok(db.execute(
                "UPDATE team_dispatch_closures SET attempted_ms=?2 WHERE dispatch_id=?1",
                params![id.0.to_string(), now as i64],
            )? == 1)
        })
    }

    pub(crate) fn confirm_team_closure(&self, id: DispatchId) -> Result<(), StorageError> {
        self.with_conn(|db| {
            db.execute("DELETE FROM team_dispatch_closures WHERE dispatch_id=?1", [id.0.to_string()])?;
            Ok(())
        })
    }

    /// A crash after acknowledging a response can leave no live consent waiter.
    /// Interrupted streams also need to reconcile with the receiver before resending.
    pub(crate) fn recover_team_consents(
        &self,
        sender: DeviceId,
        now: u64,
    ) -> Result<(), StorageError> {
        self.with_conn(|conn| {
            conn.execute(
                "UPDATE team_dispatches SET status='queued_offline'
                 WHERE direction='outgoing' AND sender_device_id=?1
                   AND status IN ('awaiting_consent','streaming')
                   AND (expires_at_ms IS NULL OR expires_at_ms > ?2
                        OR dispatch_id IN (SELECT dispatch_id FROM team_pending_receipts))
                   AND dispatch_id IN (SELECT dispatch_id FROM team_dispatch_consents)",
                params![sender.to_hex(), now as i64],
            )?;
            Ok(())
        })
    }

    /// The caller holds the ownership lock until commit. Never tear down
    /// another worker's active stream or wait for a restart after a write fault.
    pub(crate) fn recover_idle_team_consents(
        &self, sender: DeviceId, now: u64, active: &std::collections::HashSet<DispatchId>,
    ) -> Result<(), StorageError> {
        let owners = serde_json::to_string(&active.iter().map(|id| id.0).collect::<Vec<_>>())
            .map_err(|e| StorageError::Corrupt(e.to_string()))?;
        self.with_conn(|db| {
            db.execute(
                "UPDATE team_dispatches SET status='queued_offline' WHERE dispatch_id IN (
                    SELECT d.dispatch_id FROM team_dispatches d
                    JOIN team_dispatch_consents c USING(dispatch_id)
                    WHERE d.direction='outgoing' AND d.sender_device_id=?1
                      AND d.status IN ('awaiting_consent','streaming')
                      AND (d.expires_at_ms IS NULL OR d.expires_at_ms > ?2
                           OR d.dispatch_id IN (SELECT dispatch_id FROM team_pending_receipts))
                      AND d.dispatch_id NOT IN (SELECT value FROM json_each(?3))
                    ORDER BY d.last_attempt_ms, d.created_at_ms, d.dispatch_id LIMIT 64
                 )",
                params![sender.to_hex(), now as i64, owners],
            )?;
            Ok(())
        })
    }

    /// An older peer's generic reply provides neither a receipt nor new consent.
    /// Pace probes on the dispatch itself so dormant deliveries need no RAM.
    pub(crate) fn defer_team_confirmation(&self, id: DispatchId, now: u64) -> Result<bool, StorageError> {
        self.with_conn(|db| {
            Ok(db.execute(
                "UPDATE team_dispatches SET status='queued_offline', updated_at_ms=?2,
                        error_reason='Awaiting delivery confirmation', probe_after_ms=?2+30000
                 WHERE dispatch_id=?1 AND direction='outgoing' AND accepted_items>0
                   AND status IN ('queued_offline','offering')",
                params![id.0.to_string(), now as i64],
            )? == 1)
        })
    }

    /// A lost FIN or completion ACK is ambiguous. Only the streaming owner can
    /// requeue it, preserving the exact grants and never reviving a terminal row.
    pub(crate) fn retry_team_stream(&self, id: DispatchId, now: u64) -> Result<bool, StorageError> {
        self.with_conn(|conn| {
            Ok(conn.execute(
                "UPDATE team_dispatches SET status='queued_offline', updated_at_ms=?2
                 WHERE dispatch_id=?1 AND direction='outgoing' AND status='streaming'
                   AND (expires_at_ms IS NULL OR expires_at_ms > ?2)
                   AND EXISTS (SELECT 1 FROM team_dispatch_consents WHERE dispatch_id=?1)",
                params![id.0.to_string(), now as i64],
            )? == 1)
        })
    }

    pub(crate) fn pending_team_responses(&self, now: u64) -> Result<Vec<(DispatchId, DeviceId)>, StorageError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT d.dispatch_id, d.sender_device_id FROM team_dispatch_consents c
                 JOIN team_dispatches d ON d.dispatch_id=c.dispatch_id
                 WHERE c.delivered=0 AND d.direction='incoming'
                   AND d.status IN ('streaming','declined')
                   AND (d.expires_at_ms IS NULL OR d.expires_at_ms > ?1)
                 ORDER BY ROW_NUMBER() OVER (PARTITION BY d.sender_device_id
                           ORDER BY d.last_attempt_ms, d.created_at_ms, d.dispatch_id),
                          d.last_attempt_ms, d.created_at_ms, d.dispatch_id LIMIT 64",
            )?;
            let rows = stmt.query_map([now as i64], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            rows.map(|r| {
                let (id, peer) = r?;
                Ok((DispatchId(parse_uuid(&id, "dispatch_id")?), parse_device_id(&peer)?))
            }).collect()
        })
    }

    pub(crate) fn team_response_confirmed(&self, id: DispatchId) -> Result<bool, StorageError> {
        self.with_conn(|db| {
            Ok(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM team_dispatches d
                 JOIN team_dispatch_consents c USING(dispatch_id)
                 WHERE d.dispatch_id=?1 AND d.direction='incoming' AND
                    (d.status='accepted_verified' OR
                     (c.delivered=1 AND d.status IN ('streaming', 'declined'))))",
                [id.0.to_string()], |r| r.get(0),
            )?)
        })
    }

    pub(crate) fn mark_team_response_delivered(&self, id: DispatchId) -> Result<(), StorageError> {
        self.with_conn(|conn| {
            conn.execute(
                "UPDATE team_dispatch_consents SET delivered=1 WHERE dispatch_id=?1",
                [id.0.to_string()],
            )?;
            Ok(())
        })
    }

    /// Source and destination as reviewed, keyed by the immutable manifest index.
    pub fn dispatch_review_spaces(
        &self,
        id: DispatchId,
    ) -> Result<HashMap<u32, (SpaceId, SpaceId)>, StorageError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT item_index, source_space, target_space FROM team_dispatch_spaces WHERE dispatch_id = ?1",
            )?;
            let mut rows = stmt.query(params![id.0.to_string()])?;
            let mut spaces = HashMap::new();
            while let Some(row) = rows.next()? {
                let decode = |v| SpaceId::from_u8(v)
                    .ok_or_else(|| StorageError::Corrupt("Invalid reviewed Space".into()));
                spaces.insert(row.get(0)?, (decode(row.get(1)?)?, decode(row.get(2)?)?));
            }
            Ok(spaces)
        })
    }

    /// Replies can arrive after cancellation, expiry, revocation or completion.
    /// Check the persisted state in the write itself. A retry has a new ID.
    pub fn update_team_dispatch_status(
        &self,
        dispatch_id: DispatchId,
        status: TeamDispatchStatus,
        error_reason: Option<&str>,
        updated_at_ms: u64,
    ) -> Result<bool, StorageError> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE team_dispatches
                 SET status = ?2,
                     error_reason = ?3,
                     updated_at_ms = ?4,
                     last_attempt_ms = CASE
                         WHEN ?2 = 'queued_offline' THEN MAX(
                             COALESCE((SELECT MAX(last_attempt_ms) FROM team_dispatches), 0) + 1,
                             ?4
                         )
                         ELSE last_attempt_ms
                     END
                 WHERE dispatch_id = ?1
                   AND status IN ('offering', 'queued_offline', 'awaiting_consent', 'streaming')
                   AND (?2 != 'expired' OR dispatch_id NOT IN (SELECT dispatch_id FROM team_pending_receipts))
                   AND (?2 NOT IN ('queued_offline', 'awaiting_consent')
                        OR status IN ('offering', 'queued_offline'))",
                params![
                    dispatch_id.0.to_string(),
                    status.as_str(),
                    error_reason,
                    updated_at_ms as i64,
                ],
            )?;
            Ok(changed > 0)
        })
    }

    /// Advances `last_attempt_ms` strictly monotonically for an outgoing retryable dispatch so
    /// fair round-robin retry scheduling rotates through all queued offers without starving #65+.
    pub fn mark_team_dispatch_attempted(
        &self,
        dispatch_id: DispatchId,
        attempted_at_ms: u64,
    ) -> Result<bool, StorageError> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE team_dispatches
                 SET last_attempt_ms = MAX(
                     COALESCE((SELECT MAX(last_attempt_ms) FROM team_dispatches), 0) + 1,
                     ?2
                 )
                 WHERE dispatch_id = ?1
                   AND direction = 'outgoing'
                   AND status IN ('queued_offline', 'offering')",
                params![dispatch_id.0.to_string(), attempted_at_ms as i64],
            )?;
            Ok(changed > 0)
        })
    }

    /// Batch variant of [`Self::mark_team_dispatch_attempted`] executed in one transaction,
    /// assigning strictly ascending `last_attempt_ms` values to preserve exact FIFO round-robin
    /// order across retry cycles even when many offers are attempted within the same millisecond.
    pub fn mark_team_dispatches_attempted(
        &self,
        dispatch_ids: &[DispatchId],
        attempted_at_ms: u64,
    ) -> Result<usize, StorageError> {
        if dispatch_ids.is_empty() {
            return Ok(0);
        }
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let current_max: i64 = tx.query_row(
                "SELECT COALESCE(MAX(last_attempt_ms), 0) FROM team_dispatches",
                [],
                |r| r.get(0),
            )?;
            let mut next_ts = (attempted_at_ms as i64).max(current_max.saturating_add(1));
            let mut total = 0usize;
            {
                let mut stmt = tx.prepare(
                    "UPDATE team_dispatches
                     SET last_attempt_ms = ?2
                     WHERE dispatch_id = ?1 AND (
                         (direction = 'outgoing' AND status IN ('queued_offline', 'offering'))
                         OR (direction = 'incoming' AND status IN ('streaming', 'declined'))
                     )",
                )?;
                for id in dispatch_ids {
                    let changed = stmt.execute(params![id.0.to_string(), next_ts])?;
                    if changed > 0 {
                        total += changed;
                        next_ts = next_ts.saturating_add(1);
                    }
                }
            }
            tx.commit()?;
            Ok(total)
        })
    }

    /// Decide from the durable manifest even if the source is gone.
    pub(crate) fn decline_outgoing_dispatch(
        &self, id: DispatchId, reason: Option<&str>, now: u64,
    ) -> Result<bool, StorageError> {
        self.with_conn(|db| {
            let tx = db.transaction()?;
            let key = id.0.to_string();
            if tx.execute(
                "UPDATE team_dispatches SET status='declined', error_reason=?2, updated_at_ms=?3
                 WHERE dispatch_id=?1 AND direction='outgoing'
                   AND status IN ('offering','queued_offline','awaiting_consent')
                   AND (expires_at_ms IS NULL OR expires_at_ms > ?3)",
                params![key, reason, now as i64],
            )? != 1 {
                return Ok(false);
            }
            tx.execute("UPDATE team_dispatch_items SET decision='skipped' WHERE dispatch_id=?1", [key])?;
            tx.commit()?;
            Ok(true)
        })
    }

    pub(crate) fn has_team_payload_bindings(&self, id: DispatchId) -> Result<bool, StorageError> {
        self.with_conn(|db| {
            Ok(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM team_dispatch_payloads WHERE dispatch_id=?1)",
                [id.0.to_string()], |row| row.get(0),
            )?)
        })
    }

    /// Grant precisely the payloads about to go on the wire. Roll back all
    /// capabilities if a status write fails or a reviewed payload changed.
    pub(crate) fn begin_team_stream(
        &self,
        id: DispatchId,
        selected: &[(u32, Uuid)],
        work_safe: bool,
        mut bind: impl FnMut(u32, Uuid, &PasteRecord) -> Option<[u8; 32]>,
    ) -> Result<TeamStreamGrant, StorageError> {
        self.with_conn(|db| {
            let tx = db.transaction()?;
            let key = id.0.to_string();
            let deadline: Option<Option<i64>> = tx.query_row(
                "SELECT expires_at_ms FROM team_dispatches WHERE dispatch_id=?1
                   AND direction='outgoing' AND status='awaiting_consent'
                   AND NOT EXISTS (SELECT 1 FROM team_pending_receipts WHERE dispatch_id=?1)",
                [&key], |row| row.get(0),
            ).optional()?;
            let Some(deadline) = deadline else { return Ok(TeamStreamGrant::Inactive) };
            let now = crate::clock::now_unix_ms() as i64;
            if deadline.is_some_and(|limit| limit <= now) {
                return Ok(TeamStreamGrant::Expired);
            }
            if tx.execute(
                "UPDATE team_dispatches SET status='streaming', accepted_items=?2, transferred_bytes=0,
                        updated_at_ms=?3, error_reason=NULL, probe_after_ms=NULL
                 WHERE dispatch_id=?1 AND status='awaiting_consent'",
                params![key, selected.len() as i64, now],
            )? != 1 {
                return Ok(TeamStreamGrant::Inactive);
            }
            tx.execute("UPDATE team_dispatch_items SET decision='skipped' WHERE dispatch_id=?1", [&key])?;
            for &(index, team_item_id) in selected {
                // Revalidate visibility and the reviewed Space in the same
                // transaction as the capability grant. The callback hashes
                // exactly the sanitized payload that will be transmitted.
                let bytes: Option<Vec<u8>> = tx.query_row(
                    "SELECT p.record_cbor FROM team_dispatch_items i
                     JOIN paste_items p ON p.id=i.source_paste_id
                     LEFT JOIN team_dispatch_spaces s USING(dispatch_id,item_index)
                     WHERE i.dispatch_id=?1 AND i.item_index=?2 AND i.team_item_id=?3
                       AND p.is_deleted=0 AND p.local_only_deleted=0
                       AND (p.expires_at_ms IS NULL OR p.expires_at_ms>?4)
                       AND (s.source_space IS NULL OR s.source_space=p.space_id)
                       AND (?5=0 OR (p.space_id=?6 AND (s.target_space IS NULL OR s.target_space=?6)))",
                    params![key, index, team_item_id.to_string(), now, work_safe, SpaceId::Work.as_u8()],
                    |r| r.get(0),
                ).optional()?;
                let Some(bytes) = bytes else { return Ok(TeamStreamGrant::PayloadChanged) };
                let Ok(record) = ciborium::from_reader(bytes.as_slice()) else { return Ok(TeamStreamGrant::PayloadChanged) };
                let Some(digest) = bind(index, team_item_id, &record) else { return Ok(TeamStreamGrant::PayloadChanged) };
                if tx.execute(
                    "UPDATE team_dispatch_items SET decision='accepted'
                     WHERE dispatch_id=?1 AND item_index=?2 AND EXISTS (
                         SELECT 1 FROM team_dispatch_payloads
                         WHERE dispatch_id=?1 AND item_index=?2 AND digest=?3
                     )",
                    params![key, index, digest.as_slice()],
                )? != 1 {
                    return Ok(TeamStreamGrant::PayloadChanged);
                }
            }
            if deadline.is_some_and(|limit| limit <= crate::clock::now_unix_ms() as i64) {
                return Ok(TeamStreamGrant::Expired);
            }
            tx.commit()?;
            Ok(TeamStreamGrant::Granted)
        })
    }

    pub fn update_team_dispatch_progress(
        &self,
        dispatch_id: DispatchId,
        accepted_items: u32,
        transferred_bytes: u64,
        updated_at_ms: u64,
    ) -> Result<bool, StorageError> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE team_dispatches
                 SET accepted_items = ?2, transferred_bytes = ?3, updated_at_ms = ?4
                 WHERE dispatch_id = ?1 AND status = 'streaming'",
                params![
                    dispatch_id.0.to_string(),
                    accepted_items as i64,
                    transferred_bytes as i64,
                    updated_at_ms as i64,
                ],
            )?;
            Ok(changed > 0)
        })
    }

    pub fn complete_team_dispatch_verified(
        &self,
        dispatch_id: DispatchId,
        verified_items: &[(u32, [u8; 32])],
        transferred_bytes: u64,
        aggregate_blake3: &[u8; 32],
        updated_at_ms: u64,
        inbox: Option<(&str, &[TeamInboxItemRow])>,
    ) -> Result<bool, StorageError> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let changed = tx.execute(
                "UPDATE team_dispatches
                 SET status = 'accepted_verified',
                     accepted_items = ?2,
                     transferred_bytes = ?3,
                     aggregate_blake3 = ?4,
                     error_reason = NULL,
                     updated_at_ms = ?5
                 WHERE dispatch_id = ?1 AND (
                    status = 'streaming' OR (
                        direction='outgoing' AND status IN ('queued_offline','awaiting_consent')
                        AND EXISTS (SELECT 1 FROM team_pending_receipts
                                    WHERE dispatch_id=?1 AND aggregate_blake3=?4)
                    )
                 )",
                params![
                    dispatch_id.0.to_string(),
                    verified_items.len() as i64,
                    transferred_bytes as i64,
                    aggregate_blake3.as_slice(),
                    updated_at_ms as i64,
                ],
            )?;
            if changed == 0 {
                return Ok(false);
            }
            // A late completion must not mark any children verified or publish
            // anything to the Inbox if cancellation won the parent update.
            for &(index, digest) in verified_items {
                if tx.execute(
                    "UPDATE team_dispatch_items
                     SET decision = 'verified', verified_blake3 = ?3
                     WHERE dispatch_id = ?1 AND item_index = ?2
                       AND content_hash = ?3 AND decision = ?4",
                    params![
                        dispatch_id.0.to_string(),
                        index,
                        digest.as_slice(),
                        if inbox.is_some() {
                            "pending"
                        } else {
                            "accepted"
                        },
                    ],
                )? != 1
                {
                    return Err(StorageError::Corrupt("Invalid Team item receipt".into()));
                }
            }
            tx.execute("DELETE FROM team_pending_receipts WHERE dispatch_id=?1", [dispatch_id.0.to_string()])?;
            if let Some((team_name, items)) = inbox {
                for item in items {
                    Self::insert_team_inbox_item_in(&tx, item, team_name)?;
                }
            }
            tx.commit()?;
            Ok(true)
        })
    }

    pub fn list_queued_offline_dispatches(
        &self,
        recipient_device_id: DeviceId,
        now_ms: u64,
    ) -> Result<Vec<TeamDispatchRow>, StorageError> {
        self.queued_dispatches_for_team(recipient_device_id, None, now_ms)
    }

    pub(crate) fn queued_dispatches_for_team(
        &self,
        recipient_device_id: DeviceId,
        team: Option<TeamCircleId>,
        now_ms: u64,
    ) -> Result<Vec<TeamDispatchRow>, StorageError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT dispatch_id, batch_id, team_circle_id, direction,
                        sender_user_id, sender_user_name, sender_device_id, sender_device_name,
                        recipient_user_id, recipient_user_name, recipient_device_id, recipient_device_name,
                        status, note, total_items, accepted_items, total_bytes, transferred_bytes,
                        aggregate_blake3, error_reason, expires_at_ms, created_at_ms, updated_at_ms
                 FROM team_dispatches
                 WHERE direction = 'outgoing'
                   AND status IN ('queued_offline', 'offering')
                   AND recipient_device_id = ?1
                   AND (?3 IS NULL OR team_circle_id = ?3)
                   AND (dispatch_id IN (SELECT dispatch_id FROM team_pending_receipts)
                        OR ((expires_at_ms IS NULL OR expires_at_ms > ?2)
                            AND (probe_after_ms IS NULL OR probe_after_ms <= ?2 OR updated_at_ms > ?2)))
                 ORDER BY last_attempt_ms ASC, created_at_ms ASC, dispatch_id ASC LIMIT CASE WHEN ?3 IS NULL THEN -1 ELSE 64 END",
            )?;
            let rows = stmt.query_map(
                params![recipient_device_id.to_hex(), now_ms as i64, team.map(|tid| tid.to_hex())],
                row_to_team_dispatch,
            )?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row??);
            }
            Ok(out)
        })
    }

    pub fn list_all_queued_offline_dispatches(
        &self,
        now_ms: u64,
    ) -> Result<Vec<TeamDispatchRow>, StorageError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT dispatch_id, batch_id, team_circle_id, direction,
                        sender_user_id, sender_user_name, sender_device_id, sender_device_name,
                        recipient_user_id, recipient_user_name, recipient_device_id, recipient_device_name,
                        status, note, total_items, accepted_items, total_bytes, transferred_bytes,
                        aggregate_blake3, error_reason, expires_at_ms, created_at_ms, updated_at_ms
                 FROM team_dispatches
                 WHERE direction = 'outgoing'
                   AND status IN ('queued_offline', 'offering')
                   AND (dispatch_id IN (SELECT dispatch_id FROM team_pending_receipts)
                        OR ((expires_at_ms IS NULL OR expires_at_ms > ?1)
                            AND (probe_after_ms IS NULL OR probe_after_ms <= ?1 OR updated_at_ms > ?1)))
                 ORDER BY ROW_NUMBER() OVER (PARTITION BY recipient_device_id
                              ORDER BY last_attempt_ms, created_at_ms, dispatch_id),
                          last_attempt_ms ASC, created_at_ms ASC, dispatch_id ASC
                 LIMIT 64",
            )?;
            let rows = stmt.query_map(params![now_ms as i64], row_to_team_dispatch)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row??);
            }
            Ok(out)
        })
    }

    /// Lists all unexpired incoming dispatches currently in `awaiting_consent` status
    /// for startup rehydration into `TeamRuntime::pending_incoming_offers`.
    pub fn list_pending_incoming_dispatches(
        &self,
        now_ms: u64,
    ) -> Result<Vec<TeamDispatchRow>, StorageError> {
        self.list_incoming_dispatches_for_recovery(now_ms, false)
    }

    pub(crate) fn list_incoming_dispatches_for_recovery(
        &self,
        now_ms: u64,
        include_streaming: bool,
    ) -> Result<Vec<TeamDispatchRow>, StorageError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT dispatch_id, batch_id, team_circle_id, direction,
                        sender_user_id, sender_user_name, sender_device_id, sender_device_name,
                        recipient_user_id, recipient_user_name, recipient_device_id, recipient_device_name,
                        status, note, total_items, accepted_items, total_bytes, transferred_bytes,
                        aggregate_blake3, error_reason, expires_at_ms, created_at_ms, updated_at_ms
                 FROM team_dispatches
                 WHERE direction = 'incoming'
                   AND (status = 'awaiting_consent' OR (?2 AND status = 'streaming'))
                   AND (expires_at_ms IS NULL OR expires_at_ms > ?1)
                 ORDER BY created_at_ms ASC, dispatch_id ASC",
            )?;
            let rows = stmt.query_map(params![now_ms as i64, include_streaming], row_to_team_dispatch)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row??);
            }
            Ok(out)
        })
    }

    /// Includes local-only receipt recovery after the dispatch deadline.
    /// Lists all unexpired outgoing dispatches in pre-streaming states (`offering`,
    /// `queued_offline`, `awaiting_consent`) for sender-side restart recovery.
    pub fn list_recoverable_outgoing_dispatches(
        &self,
        now_ms: u64,
    ) -> Result<Vec<TeamDispatchRow>, StorageError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT dispatch_id, batch_id, team_circle_id, direction,
                        sender_user_id, sender_user_name, sender_device_id, sender_device_name,
                        recipient_user_id, recipient_user_name, recipient_device_id, recipient_device_name,
                        status, note, total_items, accepted_items, total_bytes, transferred_bytes,
                        aggregate_blake3, error_reason, expires_at_ms, created_at_ms, updated_at_ms
                 FROM team_dispatches
                 WHERE direction = 'outgoing'
                   AND status IN ('offering', 'queued_offline', 'awaiting_consent')
                   AND (expires_at_ms IS NULL OR expires_at_ms > ?1
                        OR dispatch_id IN (SELECT dispatch_id FROM team_pending_receipts))
                 ORDER BY last_attempt_ms ASC, created_at_ms ASC, dispatch_id ASC",
            )?;
            let rows = stmt.query_map(params![now_ms as i64], row_to_team_dispatch)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row??);
            }
            Ok(out)
        })
    }

    pub fn list_dispatches_for_batch(
        &self,
        batch_id: BatchId,
    ) -> Result<Vec<TeamDispatchRow>, StorageError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT dispatch_id, batch_id, team_circle_id, direction,
                        sender_user_id, sender_user_name, sender_device_id, sender_device_name,
                        recipient_user_id, recipient_user_name, recipient_device_id, recipient_device_name,
                        status, note, total_items, accepted_items, total_bytes, transferred_bytes,
                        aggregate_blake3, error_reason, expires_at_ms, created_at_ms, updated_at_ms
                 FROM team_dispatches
                 WHERE batch_id = ?1
                 ORDER BY created_at_ms ASC, dispatch_id ASC",
            )?;
            let rows = stmt.query_map(params![batch_id.0.to_string()], row_to_team_dispatch)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row??);
            }
            Ok(out)
        })
    }

    pub fn get_team_dispatch(
        &self,
        dispatch_id: DispatchId,
    ) -> Result<Option<TeamDispatchRow>, StorageError> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT dispatch_id, batch_id, team_circle_id, direction,
                        sender_user_id, sender_user_name, sender_device_id, sender_device_name,
                        recipient_user_id, recipient_user_name, recipient_device_id, recipient_device_name,
                        status, note, total_items, accepted_items, total_bytes, transferred_bytes,
                        aggregate_blake3, error_reason, expires_at_ms, created_at_ms, updated_at_ms
                 FROM team_dispatches
                 WHERE dispatch_id = ?1",
                params![dispatch_id.0.to_string()],
                row_to_team_dispatch,
            )
            .optional()?
            .transpose()
        })
    }

    pub fn list_recent_team_dispatches(
        &self,
        team_circle_id: TeamCircleId,
        limit: u32,
    ) -> Result<Vec<TeamDispatchRow>, StorageError> {
        self.list_recent_team_dispatches_in(team_circle_id, None, limit)
    }

    /// Newest dispatches of a circle, filtered by direction before the limit applies.
    pub fn list_recent_team_dispatches_in(
        &self,
        team_circle_id: TeamCircleId,
        direction: Option<TeamDispatchDirection>,
        limit: u32,
    ) -> Result<Vec<TeamDispatchRow>, StorageError> {
        let cap = if limit == 0 { 50 } else { limit.min(500) } as i64;
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT dispatch_id, batch_id, team_circle_id, direction,
                        sender_user_id, sender_user_name, sender_device_id, sender_device_name,
                        recipient_user_id, recipient_user_name, recipient_device_id, recipient_device_name,
                        status, note, total_items, accepted_items, total_bytes, transferred_bytes,
                        aggregate_blake3, error_reason, expires_at_ms, created_at_ms, updated_at_ms
                 FROM team_dispatches
                 WHERE team_circle_id = ?1 AND (?3 IS NULL OR direction = ?3)
                 ORDER BY created_at_ms DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(
                params![
                    team_circle_id.to_hex(),
                    cap,
                    direction.map(TeamDispatchDirection::as_str)
                ],
                row_to_team_dispatch,
            )?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row??);
            }
            Ok(out)
        })
    }

    /// Every device row of the newest `batches` outgoing batches, so no batch is cut in half.
    pub fn list_recent_outgoing_dispatch_batches(
        &self,
        team_circle_id: TeamCircleId,
        batches: u32,
    ) -> Result<Vec<TeamDispatchRow>, StorageError> {
        let cap = batches.clamp(1, 500) as i64;
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT dispatch_id, batch_id, team_circle_id, direction,
                        sender_user_id, sender_user_name, sender_device_id, sender_device_name,
                        recipient_user_id, recipient_user_name, recipient_device_id, recipient_device_name,
                        status, note, total_items, accepted_items, total_bytes, transferred_bytes,
                        aggregate_blake3, error_reason, expires_at_ms, created_at_ms, updated_at_ms
                 FROM team_dispatches
                 WHERE team_circle_id = ?1 AND direction = 'outgoing' AND batch_id IN (
                     SELECT batch_id FROM team_dispatches
                     WHERE team_circle_id = ?1 AND direction = 'outgoing' AND batch_id IS NOT NULL
                     GROUP BY batch_id
                     ORDER BY MAX(created_at_ms) DESC
                     LIMIT ?2)
                 ORDER BY created_at_ms DESC",
            )?;
            let rows = stmt.query_map(
                params![team_circle_id.to_hex(), cap],
                row_to_team_dispatch,
            )?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row??);
            }
            Ok(out)
        })
    }

    pub fn list_dispatch_items(
        &self,
        dispatch_id: DispatchId,
    ) -> Result<Vec<TeamDispatchItemRow>, StorageError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT dispatch_id, item_index, team_item_id, source_paste_id,
                        primary_type, title_preview, content_hash, blob_hash,
                        total_size_bytes, sender_overridden_secret != 0, decision,
                        verified_blake3, summary_cbor
                 FROM team_dispatch_items
                 WHERE dispatch_id = ?1
                 ORDER BY item_index ASC",
            )?;
            let rows = stmt.query_map(params![dispatch_id.0.to_string()], |row| {
                let did_s: String = row.get(0)?;
                let item_index: i64 = row.get(1)?;
                let team_item_id_s: String = row.get(2)?;
                let source_paste_id_s: Option<String> = row.get(3)?;
                let primary_type_i: i64 = row.get(4)?;
                let title_preview: String = row.get(5)?;
                let content_hash_raw: Vec<u8> = row.get(6)?;
                let blob_hash_raw: Option<Vec<u8>> = row.get(7)?;
                let total_size_bytes: i64 = row.get(8)?;
                let sender_overridden_secret: bool = row.get(9)?;
                let decision_s: String = row.get(10)?;
                let verified_blake3_raw: Option<Vec<u8>> = row.get(11)?;
                let summary_cbor: Vec<u8> = row.get(12)?;
                Ok((|| -> Result<TeamDispatchItemRow, StorageError> {
                    let primary_type = PasteType::from_u8(primary_type_i as u8).ok_or_else(|| {
                        StorageError::Corrupt(format!("invalid PasteType: {primary_type_i}"))
                    })?;
                    let summary: TeamOfferItemSummary =
                        ciborium::from_reader(summary_cbor.as_slice())
                            .map_err(|e| StorageError::Cbor(e.to_string()))?;
                    Ok(TeamDispatchItemRow {
                        dispatch_id: DispatchId(parse_uuid(&did_s, "dispatch_id")?),
                        item_index: item_index as u32,
                        team_item_id: parse_uuid(&team_item_id_s, "team_item_id")?,
                        source_paste_id: source_paste_id_s
                            .as_deref()
                            .map(|s| parse_uuid(s, "source_paste_id"))
                            .transpose()?,
                        primary_type,
                        title_preview,
                        content_hash: bytes_to_32(content_hash_raw, "content_hash")?,
                        blob_hash: blob_hash_raw
                            .map(|b| bytes_to_32(b, "blob_hash"))
                            .transpose()?,
                        total_size_bytes: total_size_bytes as u64,
                        sender_overridden_secret,
                        decision: TeamDispatchItemDecision::from_db_str(&decision_s)?,
                        verified_blake3: verified_blake3_raw
                            .map(|b| bytes_to_32(b, "verified_blake3"))
                            .transpose()?,
                        summary,
                    })
                })())
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row??);
            }
            Ok(out)
        })
    }

    pub fn update_dispatch_item_decision(
        &self,
        dispatch_id: DispatchId,
        item_index: u32,
        decision: TeamDispatchItemDecision,
    ) -> Result<bool, StorageError> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE team_dispatch_items SET decision = ?3
                 WHERE dispatch_id = ?1 AND item_index = ?2
                   AND EXISTS (SELECT 1 FROM team_dispatches
                               WHERE dispatch_id = ?1 AND status IN ('awaiting_consent', 'streaming'))",
                params![
                    dispatch_id.0.to_string(),
                    item_index as i64,
                    decision.as_str()
                ],
            )?;
            Ok(changed > 0)
        })
    }

    /// Cancels all pending / active outgoing dispatches targeting a revoked device in `team_circle_id`,
    /// immediately revoking any live capability grants for that device.
    pub fn purge_outbox_for_device(
        &self,
        team_circle_id: TeamCircleId,
        target_device_id: DeviceId,
        now_ms: u64,
    ) -> Result<usize, StorageError> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE team_dispatches
                 SET status = 'cancelled',
                     error_reason = 'device_revoked',
                     updated_at_ms = ?3
                 WHERE team_circle_id = ?1
                   AND direction = 'outgoing'
                   AND recipient_device_id = ?2
                   AND status IN ('queued_offline', 'offering', 'awaiting_consent', 'streaming')",
                params![
                    team_circle_id.to_hex(),
                    target_device_id.to_hex(),
                    now_ms as i64
                ],
            )?;
            Ok(changed)
        })
    }

    // ── 4. Scoped Capability-Grant Authorization ────────────────────────────────────────────────

    /// Authorizes a peer device to pull `blob_hash` for `dispatch_id` ONLY IF:
    /// 1. `dispatch_id` is an `'outgoing'` dispatch targeting `recipient_device_id`
    /// 2. Its status is `'streaming'` and it is not expired (`expires_at_ms IS NULL OR > now_ms`)
    /// 3. Its parent `team_circles` row is `'active'` and not expired
    /// 4. `team_dispatch_items` holds a grant `(dispatch_id, blob_hash)` with
    ///    `decision IN ('accepted', 'verified')`
    pub fn authorize_team_blob_pull(
        &self,
        dispatch_id: DispatchId,
        recipient_device_id: DeviceId,
        blob_hash: &[u8; 32],
        now_ms: u64,
    ) -> Result<bool, StorageError> {
        self.with_conn(|conn| {
            let allowed: bool = conn.query_row(
                "SELECT EXISTS(
                    SELECT 1
                    FROM team_dispatches d
                    JOIN team_circles c ON c.team_circle_id = d.team_circle_id
                    JOIN team_dispatch_items i ON i.dispatch_id = d.dispatch_id
                    WHERE d.dispatch_id = ?1
                      AND d.direction = 'outgoing'
                      AND d.recipient_device_id = ?2
                      AND d.status = 'streaming'
                      AND (d.expires_at_ms IS NULL OR d.expires_at_ms > ?4)
                      AND c.status = 'active'
                      AND (c.expires_at_ms IS NULL OR c.expires_at_ms > ?4)
                      AND i.blob_hash = ?3
                      AND i.decision IN ('accepted', 'verified')
                 )",
                params![
                    dispatch_id.0.to_string(),
                    recipient_device_id.to_hex(),
                    blob_hash.as_slice(),
                    now_ms as i64,
                ],
                |r| r.get(0),
            )?;
            Ok(allowed)
        })
    }

    // ── 5. Strictly Quarantined Team Inbox ──────────────────────────────────────────────────────

    /// Inserts an accepted incoming Team item STRICTLY into `team_inbox_items` + `team_inbox_fts`.
    /// NEVER writes to Personal `paste_items` or `paste_fts`.
    pub fn insert_team_inbox_item(
        &self,
        item: &TeamInboxItemRow,
        team_name: &str,
    ) -> Result<(), StorageError> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            Self::insert_team_inbox_item_in(&tx, item, team_name)?;
            tx.commit()?;
            Ok(())
        })
    }

    fn insert_team_inbox_item_in(
        tx: &rusqlite::Transaction<'_>,
        item: &TeamInboxItemRow,
        team_name: &str,
    ) -> Result<(), StorageError> {
        item.payload
            .validate_file_paths()
            .map_err(StorageError::UnsafePath)?;

        let mut payload_cbor = Vec::new();
        ciborium::into_writer(&item.payload, &mut payload_cbor)
            .map_err(|e| StorageError::Cbor(e.to_string()))?;

        let item_id_str = item.team_item_id.to_string();
        let search_text = extract_team_inbox_search_text(item);
        let sender_fts = tokenize_fts_text(&item.sender_user_name);
        let team_fts = tokenize_fts_text(team_name);

        let written = tx.execute(
            "INSERT INTO team_inbox_items (
                team_item_id, dispatch_id, team_circle_id,
                sender_user_id, sender_user_name, sender_device_name,
                primary_type, title_preview, content_hash, total_size_bytes,
                marked_sensitive, is_read, is_dismissed,
                promoted_paste_id, saved_file_dir, expires_at_ms,
                received_at_ms, payload_cbor
             ) VALUES (
                ?1, ?2, ?3,
                ?4, ?5, ?6,
                ?7, ?8, ?9, ?10,
                ?11, ?12, ?13,
                ?14, ?15, ?16,
                ?17, ?18
             )
             ON CONFLICT(team_item_id) DO UPDATE SET
                title_preview = excluded.title_preview,
                total_size_bytes = excluded.total_size_bytes,
                marked_sensitive = excluded.marked_sensitive,
                saved_file_dir = COALESCE(excluded.saved_file_dir, team_inbox_items.saved_file_dir),
                expires_at_ms = excluded.expires_at_ms,
                payload_cbor = excluded.payload_cbor
             WHERE team_inbox_items.dispatch_id = excluded.dispatch_id
                AND team_inbox_items.content_hash = excluded.content_hash",
            params![
                &item_id_str,
                item.dispatch_id.0.to_string(),
                item.team_circle_id.to_hex(),
                item.sender_user_id.to_hex(),
                &item.sender_user_name,
                &item.sender_device_name,
                item.primary_type.as_u8() as i64,
                &item.title_preview,
                item.content_hash.as_slice(),
                item.total_size_bytes as i64,
                item.marked_sensitive as i64,
                item.is_read as i64,
                item.is_dismissed as i64,
                item.promoted_paste_id.map(|id| id.to_string()),
                item.saved_file_dir.as_deref(),
                item.expires_at_ms.map(|v| v as i64),
                item.received_at_ms as i64,
                payload_cbor,
            ],
        )?;
        if written == 0 {
            // Another delivery may never replace an item that already arrived.
            return Err(StorageError::Corrupt("Team item id is already in use".into()));
        }

        tx.execute(
            "DELETE FROM team_inbox_fts WHERE team_item_id = ?1",
            params![&item_id_str],
        )?;
        if !item.is_dismissed {
            tx.execute(
                "INSERT INTO team_inbox_fts (team_item_id, search_text, sender_name, team_name)
                 VALUES (?1, ?2, ?3, ?4)",
                params![&item_id_str, &search_text, &sender_fts, &team_fts],
            )?;
        }
        Ok(())
    }

    /// Whether an earlier incoming dispatch already used one of these item ids.
    pub(crate) fn team_item_ids_in_use(
        &self,
        dispatch: DispatchId,
        ids: &[Uuid],
    ) -> Result<bool, StorageError> {
        let ids = serde_json::to_string(ids).map_err(|e| StorageError::Corrupt(e.to_string()))?;
        self.with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM team_inbox_items
                    WHERE team_item_id IN (SELECT value FROM json_each(?2)) AND dispatch_id != ?1
                    UNION ALL
                    SELECT 1 FROM team_dispatch_items i JOIN team_dispatches d USING(dispatch_id)
                    WHERE i.team_item_id IN (SELECT value FROM json_each(?2))
                      AND i.dispatch_id != ?1 AND d.direction = 'incoming'
                      AND d.status IN ('awaiting_consent', 'streaming'))",
                params![dispatch.0.to_string(), ids],
                |r| r.get(0),
            )?)
        })
    }

    /// Hashes of the files that visible Team Inbox items still need.
    pub(crate) fn referenced_team_files(&self, now_ms: u64) -> Result<HashSet<[u8; 32]>, StorageError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT payload_cbor FROM team_inbox_items
                 WHERE is_dismissed = 0 AND (expires_at_ms IS NULL OR expires_at_ms > ?1)",
            )?;
            let mut rows = stmt.query([now_ms as i64])?;
            let mut used = HashSet::new();
            while let Some(row) = rows.next()? {
                let cbor = row.get_ref(0)?.as_blob().unwrap_or_default();
                let Ok(payload) = ciborium::from_reader::<TeamItemPayload, _>(cbor) else { continue };
                for blob in payload.representations.iter().filter_map(|r| r.blob_ref.as_ref()) {
                    used.insert(blob.blob_hash);
                    used.extend(blob.file_manifest.iter().map(|f| f.blake3));
                }
            }
            Ok(used)
        })
    }

    pub(crate) fn save_team_farewell(
        &self,
        team: TeamCircleId,
        chain: &[TeamEpoch],
        now_ms: u64,
    ) -> Result<(), StorageError> {
        let mut cbor = Vec::new();
        ciborium::into_writer(chain, &mut cbor).map_err(|e| StorageError::Cbor(e.to_string()))?;
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO team_farewells(team_circle_id, chain_cbor, expires_at_ms) VALUES (?1, ?2, ?3)
                 ON CONFLICT(team_circle_id) DO UPDATE SET
                    chain_cbor = excluded.chain_cbor, expires_at_ms = excluded.expires_at_ms",
                params![team.to_hex(), cbor, now_ms.saturating_add(TEAM_FAREWELL_MS) as i64],
            )?;
            Ok(())
        })
    }

    pub(crate) fn team_farewell(
        &self,
        team: TeamCircleId,
        now_ms: u64,
    ) -> Result<Option<Vec<TeamEpoch>>, StorageError> {
        self.with_conn(|conn| {
            let cbor: Option<Vec<u8>> = conn.query_row(
                "SELECT chain_cbor FROM team_farewells WHERE team_circle_id = ?1 AND expires_at_ms > ?2",
                params![team.to_hex(), now_ms as i64], |r| r.get(0),
            ).optional()?;
            cbor.map(|bytes| ciborium::from_reader(bytes.as_slice())
                .map_err(|e| StorageError::Cbor(e.to_string()))).transpose()
        })
    }

    pub fn get_team_inbox_item(
        &self,
        team_item_id: Uuid,
    ) -> Result<Option<TeamInboxItemRow>, StorageError> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT team_item_id, dispatch_id, team_circle_id,
                        sender_user_id, sender_user_name, sender_device_name,
                        primary_type, title_preview, content_hash, total_size_bytes,
                        marked_sensitive != 0, is_read != 0, is_dismissed != 0,
                        promoted_paste_id, saved_file_dir, expires_at_ms,
                        received_at_ms, payload_cbor
                 FROM team_inbox_items
                 WHERE team_item_id = ?1",
                params![team_item_id.to_string()],
                row_to_team_inbox_item,
            )
            .optional()?
            .transpose()
        })
    }

    pub fn list_team_inbox_items(
        &self,
        team_circle_id: Option<TeamCircleId>,
        include_dismissed: bool,
        now_ms: u64,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<TeamInboxItemRow>, StorageError> {
        let cap = if limit == 0 { 50 } else { limit.min(500) } as i64;
        self.query_team_inbox(team_circle_id, include_dismissed, now_ms, cap, offset)
    }

    /// Every visible item, newest first.
    pub(crate) fn all_team_inbox_items(
        &self,
        team_circle_id: Option<TeamCircleId>,
        now_ms: u64,
    ) -> Result<Vec<TeamInboxItemRow>, StorageError> {
        self.query_team_inbox(team_circle_id, false, now_ms, -1, 0)
    }

    fn query_team_inbox(
        &self,
        team_circle_id: Option<TeamCircleId>,
        include_dismissed: bool,
        now_ms: u64,
        cap: i64,
        offset: u32,
    ) -> Result<Vec<TeamInboxItemRow>, StorageError> {
        let off = offset as i64;
        let tid_hex = team_circle_id.map(|t| t.to_hex());

        self.with_conn(|conn| {
            let mut sql = String::from(
                "SELECT team_item_id, dispatch_id, team_circle_id,
                        sender_user_id, sender_user_name, sender_device_name,
                        primary_type, title_preview, content_hash, total_size_bytes,
                        marked_sensitive != 0, is_read != 0, is_dismissed != 0,
                        promoted_paste_id, saved_file_dir, expires_at_ms,
                        received_at_ms, payload_cbor
                 FROM team_inbox_items
                 WHERE (expires_at_ms IS NULL OR expires_at_ms > :now_ms)",
            );
            if !include_dismissed {
                sql.push_str(" AND is_dismissed = 0");
            }
            if tid_hex.is_some() {
                sql.push_str(" AND team_circle_id = :tid");
            }
            sql.push_str(" ORDER BY received_at_ms DESC, team_item_id DESC LIMIT :limit OFFSET :offset");

            let mut bindings: Vec<(&str, rusqlite::types::Value)> = vec![
                (":now_ms", (now_ms as i64).into()),
                (":limit", cap.into()),
                (":offset", off.into()),
            ];
            if let Some(tid) = tid_hex {
                bindings.push((":tid", tid.into()));
            }
            let refs: Vec<(&str, &dyn rusqlite::ToSql)> = bindings
                .iter()
                .map(|(k, v)| (*k, v as &dyn rusqlite::ToSql))
                .collect();

            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(refs.as_slice(), row_to_team_inbox_item)?;
            readable_inbox_rows(rows)
        })
    }

    /// Searches ONLY `team_inbox_fts` + `team_inbox_items` (strictly isolated from Personal `paste_fts`).
    pub fn search_team_inbox(
        &self,
        query: &str,
        team_circle_id: Option<TeamCircleId>,
        now_ms: u64,
        limit: u32,
    ) -> Result<Vec<TeamInboxItemRow>, StorageError> {
        let fts_q = fts_prefix_query(query);
        if fts_q.is_empty() {
            return self.list_team_inbox_items(team_circle_id, false, now_ms, limit, 0);
        }
        let cap = if limit == 0 { 50 } else { limit.min(500) } as i64;
        let tid_hex = team_circle_id.map(|t| t.to_hex());

        self.with_conn(|conn| {
            let mut sql = String::from(
                "SELECT i.team_item_id, i.dispatch_id, i.team_circle_id,
                        i.sender_user_id, i.sender_user_name, i.sender_device_name,
                        i.primary_type, i.title_preview, i.content_hash, i.total_size_bytes,
                        i.marked_sensitive != 0, i.is_read != 0, i.is_dismissed != 0,
                        i.promoted_paste_id, i.saved_file_dir, i.expires_at_ms,
                        i.received_at_ms, i.payload_cbor
                 FROM team_inbox_fts f
                 JOIN team_inbox_items i ON i.team_item_id = f.team_item_id
                 WHERE team_inbox_fts MATCH :fts
                   AND i.is_dismissed = 0
                   AND (i.expires_at_ms IS NULL OR i.expires_at_ms > :now_ms)",
            );
            if tid_hex.is_some() {
                sql.push_str(" AND i.team_circle_id = :tid");
            }
            sql.push_str(" ORDER BY i.received_at_ms DESC, i.team_item_id DESC LIMIT :limit");

            let mut bindings: Vec<(&str, rusqlite::types::Value)> = vec![
                (":fts", fts_q.into()),
                (":now_ms", (now_ms as i64).into()),
                (":limit", cap.into()),
            ];
            if let Some(tid) = tid_hex {
                bindings.push((":tid", tid.into()));
            }
            let refs: Vec<(&str, &dyn rusqlite::ToSql)> = bindings
                .iter()
                .map(|(k, v)| (*k, v as &dyn rusqlite::ToSql))
                .collect();

            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(refs.as_slice(), row_to_team_inbox_item)?;
            readable_inbox_rows(rows)
        })
    }

    pub fn mark_team_inbox_read(&self, team_item_id: Uuid) -> Result<bool, StorageError> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE team_inbox_items SET is_read = 1 WHERE team_item_id = ?1 AND is_read = 0",
                params![team_item_id.to_string()],
            )?;
            Ok(changed > 0)
        })
    }

    pub fn dismiss_team_inbox_item(&self, team_item_id: Uuid) -> Result<bool, StorageError> {
        let id_str = team_item_id.to_string();
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let changed = tx.execute(
                "UPDATE team_inbox_items SET is_dismissed = 1, is_read = 1 WHERE team_item_id = ?1",
                params![&id_str],
            )?;
            tx.execute(
                "DELETE FROM team_inbox_fts WHERE team_item_id = ?1",
                params![&id_str],
            )?;
            tx.commit()?;
            Ok(changed > 0)
        })
    }

    /// Explicitly promotes a quarantined Team Inbox item into Personal `paste_items` (in `space_id`).
    ///
    /// **Idempotent dedup guard:** Stamps `team_inbox_items.promoted_paste_id` atomically; calling
    /// this twice for the same `team_item_id` returns the exact same Personal `Uuid` without
    /// inserting a duplicate row in `paste_items`.
    pub fn promote_team_inbox_item_to_personal(
        &self,
        team_item_id: Uuid,
        local_device_id: DeviceId,
        hlc: HlcTimestamp,
        space_id: SpaceId,
    ) -> Result<Option<Uuid>, StorageError> {
        let id_str = team_item_id.to_string();
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let row_opt: Option<(Option<String>, String, String, Vec<u8>)> = tx
                .query_row(
                    "SELECT i.promoted_paste_id, i.sender_user_name, c.name, i.payload_cbor
                     FROM team_inbox_items i
                     JOIN team_circles c ON c.team_circle_id = i.team_circle_id
                     WHERE i.team_item_id = ?1",
                    params![&id_str],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;

            let Some((existing_promoted, sender_user_name, team_name, payload_cbor)) = row_opt
            else {
                return Ok(None);
            };

            // Idempotency guard: already promoted -> return the exact existing Personal Uuid
            if let Some(promoted_str) = existing_promoted {
                let existing_id = parse_uuid(&promoted_str, "promoted_paste_id")?;
                return Ok(Some(existing_id));
            }

            let payload: TeamItemPayload = ciborium::from_reader(payload_cbor.as_slice())
                .map_err(|e| StorageError::Cbor(e.to_string()))?;
            payload
                .validate_file_paths()
                .map_err(StorageError::UnsafePath)?;

            let new_paste_id = Uuid::now_v7();
            let rec = PasteRecord {
                id: new_paste_id,
                origin_device_id: local_device_id,
                created_hlc: hlc,
                updated_hlc: hlc,
                copied_hlc: None,
                primary_type: payload.primary_type,
                content_hash: payload.content_hash,
                representations: payload.representations,
                source_app_id: None,
                source_app_name: Some(format!("{sender_user_name} · {team_name}")),
                is_code_snippet: payload.is_code_snippet,
                code_language: payload.code_language,
                color_info: payload.color_info,
                is_pinned: false,
                is_deleted: false,
                tags: vec![format!("from:{sender_user_name} · {team_name}")],
                ocr_text: payload.ocr_text,
                url_title: None,
                total_size_bytes: payload.total_size_bytes,
                // Promoted items survive ephemeral Team Circle expiry cleanly!
                expires_at_ms: None,
                relay_seen: vec![local_device_id],
                otp_info: None,
            };

            write_paste_row_with_space(&tx, &rec, &[], Some((space_id, false)))?;
            tx.execute(
                "UPDATE team_inbox_items
                 SET promoted_paste_id = ?2, is_read = 1
                 WHERE team_item_id = ?1",
                params![&id_str, new_paste_id.to_string()],
            )?;
            tx.commit()?;
            Ok(Some(new_paste_id))
        })
    }

    /// Sweeps expired Team Circles, expired in-flight dispatches, and expired unpromoted Team Inbox
    /// items (preserving anything already promoted to Personal `paste_items`).
    pub fn purge_expired_team_data(&self, now_ms: u64) -> Result<TeamPurgeSummary, StorageError> {
        self.purge_team_data_preserving_receipts(now_ms, &[])
    }

    pub(crate) fn purge_team_data_preserving_receipts(
        &self, now_ms: u64, buffered: &[Uuid],
    ) -> Result<TeamPurgeSummary, StorageError> {
        let protected = serde_json::to_string(buffered)
            .map_err(|err| StorageError::Corrupt(err.to_string()))?;
        let now = now_ms as i64;
        self.with_conn(|conn| {
            let tx = conn.transaction()?;

            // 1. Expire active circles past their TTL & wipe their secret snapshots/rosters
            let expired_circle_ids: Vec<String> = {
                let mut stmt = tx.prepare(
                    "SELECT team_circle_id FROM team_circles
                     WHERE status = 'active' AND expires_at_ms IS NOT NULL AND expires_at_ms <= ?1",
                )?;
                let rows = stmt.query_map(params![now], |r| r.get::<_, String>(0))?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            let expired_circles = expired_circle_ids.len();
            for tid in &expired_circle_ids {
                tx.execute("DELETE FROM team_pending_removals WHERE team_circle_id=?1", [tid])?;
                tx.execute("DELETE FROM team_early_cancellations WHERE team_circle_id=?1", [tid])?;
                tx.execute("DELETE FROM kv_config WHERE key='team/last_join' AND value LIKE ?1",
                    [format!("%:{tid}")])?;
                tx.execute(
                    "UPDATE team_circles
                     SET status = 'expired', snapshot_cbor = x'', updated_at_ms = ?2
                     WHERE team_circle_id = ?1",
                    params![tid, now],
                )?;
                tx.execute(
                    "DELETE FROM team_member_devices WHERE team_circle_id = ?1",
                    params![tid],
                )?;
            }

            tx.execute("DELETE FROM team_farewells WHERE expires_at_ms <= ?1", [now])?;

            // 2. Expire non-terminal dispatches past their TTL or belonging to non-active circles
            let expired_dispatches = tx.execute(
                "UPDATE team_dispatches
                 SET status = 'expired', updated_at_ms = ?1
                 WHERE status IN ('queued_offline', 'offering', 'awaiting_consent', 'streaming')
                   AND (
                       (expires_at_ms IS NOT NULL AND expires_at_ms <= ?1
                        AND dispatch_id NOT IN (SELECT dispatch_id FROM team_pending_receipts)
                        AND dispatch_id NOT IN (SELECT value FROM json_each(?2)))
                       OR (direction = 'incoming' AND status = 'awaiting_consent'
                           AND updated_at_ms <= ?3)
                       OR team_circle_id IN (
                           SELECT team_circle_id FROM team_circles WHERE status != 'active'
                       )
                   )",
                params![now, protected, now_ms.saturating_sub(TEAM_UNANSWERED_OFFER_MS) as i64],
            )?;

            // 3. Purge expired unpromoted Team Inbox items (and items from expired ephemeral/today circles)
            let expired_inbox_ids: Vec<String> = {
                let mut stmt = tx.prepare(
                    "SELECT i.team_item_id
                     FROM team_inbox_items i
                     JOIN team_circles c ON c.team_circle_id = i.team_circle_id
                     WHERE i.promoted_paste_id IS NULL
                       AND (
                           (i.expires_at_ms IS NOT NULL AND i.expires_at_ms <= ?1)
                           OR (c.status IN ('expired', 'dissolved') AND c.ttl_mode != 'persistent')
                       )",
                )?;
                let rows = stmt.query_map(params![now], |r| r.get::<_, String>(0))?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            let purged_inbox_items = expired_inbox_ids.len();
            for item_id in &expired_inbox_ids {
                tx.execute(
                    "DELETE FROM team_inbox_fts WHERE team_item_id = ?1",
                    params![item_id],
                )?;
                tx.execute(
                    "DELETE FROM team_inbox_items WHERE team_item_id = ?1",
                    params![item_id],
                )?;
            }

            tx.commit()?;
            Ok(TeamPurgeSummary {
                expired_circles,
                expired_dispatches,
                purged_inbox_items,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unisync_protocol::{
        DeviceProfile, PasteRepresentation, TeamAction, TeamCirclePolicy, TeamDeviceEntry,
        TeamEpoch, TeamEpochBody, TeamUserEntry, TeamUserProfile, UserDeviceBinding,
        SPACE_MASK_DUAL,
    };

    fn make_test_snapshot(
        team_id: TeamCircleId,
        host_user: UserId,
        host_dev: DeviceId,
        peer_user: UserId,
        peer_dev: DeviceId,
        expires_at_ms: Option<u64>,
    ) -> TeamCircleSnapshot {
        let policy = TeamCirclePolicy {
            name: "Design Sprint".into(),
            monogram: "DS".into(),
            ttl_mode: if expires_at_ms.is_some() {
                TeamTtlMode::EphemeralSession
            } else {
                TeamTtlMode::Persistent
            },
            expires_at_ms,
            join_policy: TeamJoinPolicy::CodeAndNearby,
            lan_only: true,
            allow_mesh_vpn: false,
            allow_self_device_addition: true,
            stealth_mdns: false,
        };
        let make_dev = |uid: UserId, did: DeviceId, name: &str| TeamDeviceEntry {
            profile: DeviceProfile {
                device_id: did,
                device_name: name.into(),
                platform: PlatformKind::MacOs,
                os_version: "15.0".into(),
                app_version: "0.7.0".into(),
                ed25519_pub: [0x11; 32],
                x25519_pub: [0x22; 32],
                iroh_node_id: None,
                endpoints: vec![],
                allowed_spaces: SPACE_MASK_DUAL,
            },
            binding: UserDeviceBinding {
                user_id: uid,
                device_id: did,
                issued_at_ms: 1_000,
                signature: vec![0u8; 64],
            },
            added_at_ms: 1_000,
        };
        let host_profile = TeamUserProfile {
            user_id: host_user,
            display_name: "Prabesh".into(),
            avatar_seed: 1,
            user_ed25519_pub: [0x33; 32],
        };
        let peer_profile = TeamUserProfile {
            user_id: peer_user,
            display_name: "Maya Lin".into(),
            avatar_seed: 2,
            user_ed25519_pub: [0x44; 32],
        };
        let host_entry = make_dev(host_user, host_dev, "PraBookPro");
        let peer_entry = make_dev(peer_user, peer_dev, "Maya MacBook");
        let epoch0 = TeamEpoch {
            body: TeamEpochBody {
                team_circle_id: team_id,
                epoch: 0,
                prev_epoch_hash: [0; 32],
                author_device_id: host_dev,
                author_user_id: host_user,
                timestamp_ms: 1_000,
                action: TeamAction::Create {
                    founder_user: host_profile.clone(),
                    founder_device: host_entry.clone(),
                    policy: policy.clone(),
                },
                policy,
                users: vec![
                    TeamUserEntry {
                        profile: host_profile,
                        role: TeamRole::Host,
                        devices: vec![host_entry],
                    },
                    TeamUserEntry {
                        profile: peer_profile,
                        role: TeamRole::Member,
                        devices: vec![peer_entry],
                    },
                ],
                revoked_user_ids: vec![],
                revoked_device_ids: vec![],
                dissolved: false,
            },
            signature: vec![0u8; 64],
        };
        let epoch_hash = epoch0.epoch_hash().unwrap();
        TeamCircleSnapshot {
            latest_epoch: epoch0.clone(),
            epoch_chain: vec![epoch0],
            team_secret_epoch_key: [0xAB; 32],
            key_epoch_hash: epoch_hash,
        }
    }

    #[test]
    fn authenticated_team_route_is_scoped_to_the_same_membership() {
        let storage = Storage::open_in_memory(&[0x5A; 32]).unwrap();
        let tid = TeamCircleId([1; 16]);
        let other = TeamCircleId([2; 16]);
        let peer = DeviceId([3; 16]);
        let key = [0x11; 32];
        let endpoint = "127.0.0.1:14159".parse().unwrap();
        let snapshot = |id| make_test_snapshot(
            id, UserId([1; 16]), DeviceId([2; 16]), UserId([3; 16]), peer, None,
        );
        for id in [tid, other] {
            storage.save_team_circle_snapshot(&snapshot(id), TeamRole::Host).unwrap();
        }
        storage.save_team_endpoint(tid, peer, &key, endpoint).unwrap();
        storage.save_team_circle_snapshot(&snapshot(tid), TeamRole::Host).unwrap();
        assert_eq!(storage.team_endpoint(tid, peer, &key).unwrap(), Some(endpoint));
        assert_eq!(storage.team_endpoint(other, peer, &key).unwrap(), None);
        assert_eq!(storage.team_endpoint(tid, peer, &[0x22; 32]).unwrap(), None);
        storage.wipe_team_circle_credentials(tid, TeamCircleStatus::Revoked, 2_000).unwrap();
        storage.save_team_endpoint(tid, peer, &key, endpoint).unwrap();
        storage.install_team_snapshot(&snapshot(tid), TeamRole::Host, None).unwrap();
        assert_eq!(storage.team_endpoint(tid, peer, &key).unwrap(), None);
    }

    #[test]
    fn scoped_capability_grant_and_quarantined_inbox_with_idempotent_promotion() {
        let storage = Storage::open_in_memory(&[0x5A; 32]).unwrap();
        let team_id = TeamCircleId([0x10; 16]);
        let host_user = UserId([0x01; 16]);
        let peer_user = UserId([0x02; 16]);
        let host_dev = DeviceId([0xA1; 16]);
        let peer_dev = DeviceId([0xB2; 16]);
        let other_dev = DeviceId([0xC3; 16]);

        // 1. User identity round-trip
        let uid = StoredUserIdentity {
            user_id: host_user,
            display_name: "Prabesh".into(),
            avatar_seed: 7,
            user_ed25519_pub: [0x33; 32],
            updated_at_ms: 1_000,
        };
        storage.save_user_identity(&uid).unwrap();
        assert_eq!(storage.load_user_identity().unwrap(), Some(uid));

        // 2. Save team circle snapshot & materialize member devices
        let snap = make_test_snapshot(team_id, host_user, host_dev, peer_user, peer_dev, Some(50_000));
        storage
            .save_team_circle_snapshot(&snap, TeamRole::Host)
            .unwrap();
        let circles = storage.list_team_circles(true).unwrap();
        assert_eq!(circles.len(), 1);
        assert_eq!(circles[0].monogram, "DS");
        assert_eq!(storage.list_team_member_devices(team_id).unwrap().len(), 2);
        assert_eq!(
            storage
                .set_team_sender_auto_accept(team_id, peer_user, true)
                .unwrap(),
            1
        );

        // 3. Dispatch + Scoped Capability-Grant Authorization
        let batch_id = BatchId(Uuid::now_v7());
        let dispatch_id = DispatchId(Uuid::now_v7());
        let accepted_blob = [0xAA; 32];
        let skipped_blob = [0xBB; 32];
        let unrelated_blob = [0xCC; 32];

        storage
            .create_dispatch_batch(&TeamDispatchBatchRow {
                batch_id,
                team_circle_id: team_id,
                total_unique_items: 2,
                total_recipients: 1,
                total_target_devices: 1,
                created_at_ms: 2_000,
            })
            .unwrap();
        storage
            .insert_team_dispatch(&TeamDispatchRow {
                dispatch_id,
                batch_id: Some(batch_id),
                team_circle_id: team_id,
                direction: TeamDispatchDirection::Outgoing,
                sender_user_id: host_user,
                sender_user_name: "Prabesh".into(),
                sender_device_id: host_dev,
                sender_device_name: "PraBookPro".into(),
                recipient_user_id: peer_user,
                recipient_user_name: "Maya Lin".into(),
                recipient_device_id: peer_dev,
                recipient_device_name: "Maya MacBook".into(),
                status: TeamDispatchStatus::AwaitingConsent,
                note: Some("Design assets".into()),
                total_items: 2,
                accepted_items: 0,
                total_bytes: 2048,
                transferred_bytes: 0,
                aggregate_blake3: None,
                error_reason: None,
                expires_at_ms: Some(10_000),
                created_at_ms: 2_000,
                updated_at_ms: 2_000,
            })
            .unwrap();

        let make_summary = |idx: u32, id: Uuid, hash: [u8; 32]| TeamOfferItemSummary {
            item_index: idx,
            team_item_id: id,
            primary_type: PasteType::Image,
            title_preview: format!("asset-{idx}.png"),
            content_hash: hash,
            total_size_bytes: 1024,
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            thumbnail_bytes: None,
            file_names: vec![],
            marked_sensitive: false,
        };
        let item0_id = Uuid::now_v7();
        let item1_id = Uuid::now_v7();
        storage
            .insert_team_dispatch_items(&[
                TeamDispatchItemRow {
                    dispatch_id,
                    item_index: 0,
                    team_item_id: item0_id,
                    source_paste_id: None,
                    primary_type: PasteType::Image,
                    title_preview: "asset-0.png".into(),
                    content_hash: accepted_blob,
                    blob_hash: Some(accepted_blob),
                    total_size_bytes: 1024,
                    sender_overridden_secret: false,
                    decision: TeamDispatchItemDecision::Pending,
                    verified_blake3: None,
                    summary: make_summary(0, item0_id, accepted_blob),
                },
                TeamDispatchItemRow {
                    dispatch_id,
                    item_index: 1,
                    team_item_id: item1_id,
                    source_paste_id: None,
                    primary_type: PasteType::Image,
                    title_preview: "asset-1.png".into(),
                    content_hash: skipped_blob,
                    blob_hash: Some(skipped_blob),
                    total_size_bytes: 1024,
                    sender_overridden_secret: false,
                    decision: TeamDispatchItemDecision::Skipped,
                    verified_blake3: None,
                    summary: make_summary(1, item1_id, skipped_blob),
                },
            ])
            .unwrap();

        // While awaiting_consent / pending: MUST deny!
        assert!(!storage
            .authorize_team_blob_pull(dispatch_id, peer_dev, &accepted_blob, 3_000)
            .unwrap());

        // Transition to streaming + accepted item 0
        storage
            .update_team_dispatch_status(dispatch_id, TeamDispatchStatus::Streaming, None, 3_000)
            .unwrap();
        storage
            .update_dispatch_item_decision(dispatch_id, 0, TeamDispatchItemDecision::Accepted)
            .unwrap();

        // Valid grant succeeds
        assert!(storage
            .authorize_team_blob_pull(dispatch_id, peer_dev, &accepted_blob, 3_500)
            .unwrap());
        // Wrong recipient rejected
        assert!(!storage
            .authorize_team_blob_pull(dispatch_id, other_dev, &accepted_blob, 3_500)
            .unwrap());
        // Skipped item rejected
        assert!(!storage
            .authorize_team_blob_pull(dispatch_id, peer_dev, &skipped_blob, 3_500)
            .unwrap());
        // Unrelated blob rejected
        assert!(!storage
            .authorize_team_blob_pull(dispatch_id, peer_dev, &unrelated_blob, 3_500)
            .unwrap());
        // Expired timestamp rejected
        assert!(!storage
            .authorize_team_blob_pull(dispatch_id, peer_dev, &accepted_blob, 10_000)
            .unwrap());

        // A bad second receipt must roll back both the parent and the first
        // child. The skipped item cannot be verified by a late or invalid ACK.
        assert!(storage
            .complete_team_dispatch_verified(
                dispatch_id,
                &[(0, accepted_blob), (1, skipped_blob)],
                2048,
                &[8; 32],
                3_600,
                None,
            )
            .is_err());
        let stored = storage.get_team_dispatch(dispatch_id).unwrap().unwrap();
        assert_eq!(stored.status, TeamDispatchStatus::Streaming);
        assert!(stored.aggregate_blake3.is_none());
        let children = storage.list_dispatch_items(dispatch_id).unwrap();
        assert_eq!(children[0].decision, TeamDispatchItemDecision::Accepted);
        assert!(children[0].verified_blake3.is_none());

        // A reconnect can re-acknowledge only an identical, still-pending offer.
        let mut incoming = stored.clone();
        incoming.direction = TeamDispatchDirection::Incoming;
        incoming.status = TeamDispatchStatus::AwaitingConsent;
        let mut replay = incoming.clone();
        replay.updated_at_ms += 1;
        assert!(incoming.matches_pending_offer(&replay));
        replay.sender_device_id = other_dev;
        assert!(!incoming.matches_pending_offer(&replay));
        replay = incoming.clone();
        replay.note = None;
        assert!(!incoming.matches_pending_offer(&replay));
        incoming.status = TeamDispatchStatus::Cancelled;
        assert!(!incoming.matches_pending_offer(&incoming));

        // 4. Quarantined Team Inbox NEVER leaks into Personal paste_items / paste_fts
        let inbox_id = Uuid::now_v7();
        let inbox_text = b"Quarterly sprint roadmap secret-codename-zephyr".to_vec();
        let inbox_hash = *blake3::hash(&inbox_text).as_bytes();
        storage
            .insert_team_inbox_item(
                &TeamInboxItemRow {
                    team_item_id: inbox_id,
                    dispatch_id,
                    team_circle_id: team_id,
                    sender_user_id: peer_user,
                    sender_user_name: "Maya Lin".into(),
                    sender_device_name: "Maya MacBook".into(),
                    primary_type: PasteType::Text,
                    title_preview: "Quarterly sprint roadmap".into(),
                    content_hash: inbox_hash,
                    total_size_bytes: inbox_text.len() as u64,
                    marked_sensitive: false,
                    is_read: false,
                    is_dismissed: false,
                    promoted_paste_id: None,
                    saved_file_dir: None,
                    expires_at_ms: Some(40_000),
                    received_at_ms: 4_000,
                    payload: TeamItemPayload {
                        item_index: 0,
                        team_item_id: inbox_id,
                        primary_type: PasteType::Text,
                        content_hash: inbox_hash,
                        representations: vec![PasteRepresentation {
                            rep_type: PasteType::Text,
                            mime_type: "text/plain".into(),
                            inline_data: Some(inbox_text),
                            blob_ref: None,
                            size_bytes: 47,
                        }],
                        is_code_snippet: false,
                        code_language: None,
                        color_info: None,
                        ocr_text: None,
                        total_size_bytes: 47,
                    },
                },
                "Design Sprint",
            )
            .unwrap();

        // Personal search MUST NOT see Team Inbox item
        assert!(storage.all_visible_items().unwrap().is_empty());
        assert!(storage
            .search_items(&crate::storage::SearchFilter {
                query: Some("zephyr".into()),
                ..Default::default()
            })
            .unwrap()
            .is_empty());

        // Team Inbox FTS search DOES see it
        let team_hits = storage
            .search_team_inbox("zephyr", Some(team_id), 5_000, 10)
            .unwrap();
        assert_eq!(team_hits.len(), 1);
        assert_eq!(team_hits[0].team_item_id, inbox_id);

        // 5. Idempotent promotion to Personal Work Space
        let hlc = HlcTimestamp::new(5_000, 1, host_dev);
        let p1 = storage
            .promote_team_inbox_item_to_personal(inbox_id, host_dev, hlc, SpaceId::Work)
            .unwrap()
            .expect("promoted");
        let p2 = storage
            .promote_team_inbox_item_to_personal(inbox_id, host_dev, hlc, SpaceId::Work)
            .unwrap()
            .expect("idempotent second call");
        assert_eq!(p1, p2, "duplicate promotion must return identical Personal UUID");
        assert_eq!(storage.all_visible_items().unwrap().len(), 1);
        assert_eq!(storage.get_item_space(p1).unwrap(), Some((SpaceId::Work, false)));

        // 6. Expiry purge expires circle & unpromoted items, leaving promoted Personal item intact
        let purge = storage.purge_expired_team_data(60_000).unwrap();
        assert_eq!(purge.expired_circles, 1);
        assert!(storage.load_team_circle_snapshot(team_id).unwrap().is_none());
        assert!(storage.get_item(p1).unwrap().is_some());
    }

    #[test]
    fn recent_dispatch_lists_filter_before_the_limit_and_keep_batches_whole() {
        let storage = Storage::open_in_memory(&[0x6C; 32]).unwrap();
        let team_id = TeamCircleId([0x31; 16]);
        let host_user = UserId([0x11; 16]);
        let peer_user = UserId([0x12; 16]);
        let host_dev = DeviceId([0xD1; 16]);
        let peer_dev = DeviceId([0xD2; 16]);
        let snap = make_test_snapshot(team_id, host_user, host_dev, peer_user, peer_dev, None);
        storage
            .save_team_circle_snapshot(&snap, TeamRole::Host)
            .unwrap();

        let insert = |direction, batch_id, created_at_ms| {
            storage
                .insert_team_dispatch(&TeamDispatchRow {
                    dispatch_id: DispatchId(Uuid::now_v7()),
                    batch_id,
                    team_circle_id: team_id,
                    direction,
                    sender_user_id: host_user,
                    sender_user_name: "Host".into(),
                    sender_device_id: host_dev,
                    sender_device_name: "Host Mac".into(),
                    recipient_user_id: peer_user,
                    recipient_user_name: "Peer".into(),
                    recipient_device_id: peer_dev,
                    recipient_device_name: "Peer Mac".into(),
                    status: TeamDispatchStatus::QueuedOffline,
                    note: None,
                    total_items: 1,
                    accepted_items: 0,
                    total_bytes: 1,
                    transferred_bytes: 0,
                    aggregate_blake3: None,
                    error_reason: None,
                    expires_at_ms: None,
                    created_at_ms,
                    updated_at_ms: created_at_ms,
                })
                .unwrap();
        };
        let batch = |created_at_ms| {
            let batch_id = BatchId(Uuid::now_v7());
            storage
                .create_dispatch_batch(&TeamDispatchBatchRow {
                    batch_id,
                    team_circle_id: team_id,
                    total_unique_items: 1,
                    total_recipients: 1,
                    total_target_devices: 3,
                    created_at_ms,
                })
                .unwrap();
            Some(batch_id)
        };
        let older = batch(1_000);
        let newer = batch(2_000);
        for _ in 0..3 {
            insert(TeamDispatchDirection::Outgoing, older, 1_000);
            insert(TeamDispatchDirection::Outgoing, newer, 2_000);
        }
        for _ in 0..4 {
            insert(TeamDispatchDirection::Incoming, None, 3_000);
        }

        let outgoing = storage
            .list_recent_team_dispatches_in(team_id, Some(TeamDispatchDirection::Outgoing), 4)
            .unwrap();
        assert_eq!(outgoing.len(), 4);
        assert!(outgoing
            .iter()
            .all(|r| r.direction == TeamDispatchDirection::Outgoing));

        let batch = storage
            .list_recent_outgoing_dispatch_batches(team_id, 1)
            .unwrap();
        assert_eq!(batch.len(), 3);
        assert!(batch.iter().all(|r| r.batch_id == newer));
    }

    #[test]
    fn fair_retry_scheduling_never_starves_offers_beyond_limit_64() {
        let storage = Storage::open_in_memory(&[0x6B; 32]).unwrap();
        let team_id = TeamCircleId([0x21; 16]);
        let host_user = UserId([0x11; 16]);
        let peer_user = UserId([0x12; 16]);
        let host_dev = DeviceId([0xD1; 16]);
        let peer_dev = DeviceId([0xD2; 16]);

        let snap = make_test_snapshot(team_id, host_user, host_dev, peer_user, peer_dev, None);
        storage
            .save_team_circle_snapshot(&snap, TeamRole::Host)
            .unwrap();

        let mut ordered_ids = Vec::with_capacity(70);
        let mut replies = Vec::with_capacity(70);
        for i in 0u64..70 {
            let did = DispatchId(Uuid::now_v7());
            ordered_ids.push(did);
            storage
                .insert_team_dispatch(&TeamDispatchRow {
                    dispatch_id: did,
                    batch_id: None,
                    team_circle_id: team_id,
                    direction: TeamDispatchDirection::Outgoing,
                    sender_user_id: host_user,
                    sender_user_name: "Prabesh".into(),
                    sender_device_id: host_dev,
                    sender_device_name: "PraBookPro".into(),
                    recipient_user_id: peer_user,
                    recipient_user_name: "Maya Lin".into(),
                    recipient_device_id: peer_dev,
                    recipient_device_name: "Maya MacBook".into(),
                    status: TeamDispatchStatus::QueuedOffline,
                    note: Some(format!("offer-{i}")),
                    total_items: 1,
                    accepted_items: 0,
                    total_bytes: 128,
                    transferred_bytes: 0,
                    aggregate_blake3: None,
                    error_reason: Some("peer offline".into()),
                    expires_at_ms: Some(100_000),
                    created_at_ms: 1_000 + i,
                    updated_at_ms: 1_000 + i,
                })
                .unwrap();
        }

        // Exercise the independent response queue, including declined offers.
        for (idx, &outgoing) in ordered_ids.iter().enumerate() {
            let mut row = storage.get_team_dispatch(outgoing).unwrap().unwrap();
            row.direction = TeamDispatchDirection::Incoming;
            row.status = TeamDispatchStatus::AwaitingConsent;
            row.dispatch_id = DispatchId(Uuid::now_v7());
            std::mem::swap(&mut row.sender_device_id, &mut row.recipient_device_id);
            std::mem::swap(&mut row.sender_user_id, &mut row.recipient_user_id);
            storage.insert_team_dispatch(&row).unwrap();
            let decision = if idx % 2 == 0 {
                TeamConsentDecision::AcceptAll
            } else {
                TeamConsentDecision::Declined { reason: None }
            };
            assert!(storage.decide_team_offer(row.dispatch_id, &decision, false, 4_000).unwrap());
            replies.push((row.dispatch_id, peer_dev));
        }
        assert_eq!(storage.pending_team_responses(5_000).unwrap(), &replies[..64]);
        assert_eq!(storage.mark_team_dispatches_attempted(&replies[..16].iter().map(|r| r.0).collect::<Vec<_>>(), 5_000).unwrap(), 16);
        replies.rotate_left(16);
        assert_eq!(storage.pending_team_responses(5_000).unwrap(), &replies[..64]);

        // The same device has a newer offer in another Team. Reconnect must
        // apply the Team predicate before selecting the 64 earliest rows.
        let other = TeamCircleId([0x22; 16]);
        storage.save_team_circle_snapshot(
            &make_test_snapshot(other, host_user, host_dev, peer_user, peer_dev, None),
            TeamRole::Host,
        ).unwrap();
        let mut other_row = storage.get_team_dispatch(ordered_ids[69]).unwrap().unwrap();
        other_row.dispatch_id = DispatchId(Uuid::now_v7());
        other_row.team_circle_id = other;
        other_row.created_at_ms += 1;
        storage.insert_team_dispatch(&other_row).unwrap();
        let window = storage.queued_dispatches_for_team(peer_dev, Some(other), 5_000).unwrap();
        assert_eq!(window.len(), 1);
        assert_eq!(window[0].dispatch_id, other_row.dispatch_id);
        storage.update_team_dispatch_status(other_row.dispatch_id,
            TeamDispatchStatus::Cancelled, None, 5_000).unwrap();

        // Cycle 1: first 64 oldest offers are selected.
        let cycle1 = storage.list_all_queued_offline_dispatches(5_000).unwrap();
        assert_eq!(cycle1.len(), 64);
        assert_eq!(
            cycle1.iter().map(|r| r.dispatch_id).collect::<Vec<_>>(),
            ordered_ids[..64]
        );
        let cycle1_ids: Vec<DispatchId> = cycle1.iter().map(|r| r.dispatch_id).collect();
        assert_eq!(
            storage
                .mark_team_dispatches_attempted(&cycle1_ids, 5_000)
                .unwrap(),
            64
        );

        // Cycle 2 (even at the EXACT same wall-clock ms!): offers #65..#70 MUST come first!
        let cycle2 = storage.list_all_queued_offline_dispatches(5_000).unwrap();
        assert_eq!(cycle2.len(), 64);
        let cycle2_ids: Vec<DispatchId> = cycle2.iter().map(|r| r.dispatch_id).collect();
        assert_eq!(
            &cycle2_ids[..6],
            &ordered_ids[64..70],
            "offers #65..#70 must be scheduled first on cycle 2 instead of starving behind #1..#64"
        );
        storage
            .mark_team_dispatches_attempted(&cycle2_ids, 5_000)
            .unwrap();

        // Run 10 total cycles across all 70 offers (mix of mark_team_dispatches_attempted and
        // update_team_dispatch_status(..., QueuedOffline, ...)) and verify near-uniform fairness.
        let mut counts: HashMap<DispatchId, usize> =
            ordered_ids.iter().map(|&id| (id, 0usize)).collect();
        for id in &cycle1_ids {
            *counts.get_mut(id).unwrap() += 1;
        }
        for id in &cycle2_ids {
            *counts.get_mut(id).unwrap() += 1;
        }
        for c in 2u64..10 {
            let batch = storage
                .list_all_queued_offline_dispatches(5_000 + c)
                .unwrap();
            assert_eq!(batch.len(), 64);
            for row in &batch {
                *counts.get_mut(&row.dispatch_id).unwrap() += 1;
                if c % 2 == 0 {
                    storage
                        .update_team_dispatch_status(
                            row.dispatch_id,
                            TeamDispatchStatus::QueuedOffline,
                            Some("still offline"),
                            5_000 + c,
                        )
                        .unwrap();
                } else {
                    storage
                        .mark_team_dispatch_attempted(row.dispatch_id, 5_000 + c)
                        .unwrap();
                }
            }
        }
        let min_attempts = *counts.values().min().unwrap();
        let max_attempts = *counts.values().max().unwrap();
        assert!(
            min_attempts >= 9 && max_attempts - min_attempts <= 1,
            "expected fair round-robin scheduling across all 70 offers; min={min_attempts}, max={max_attempts}"
        );
    }

    #[test]
    fn atomic_dispatch_with_items_rolls_back_and_recovers_offering_and_pending_incoming() {
        let storage = Storage::open_in_memory(&[0x7C; 32]).unwrap();
        let team_id = TeamCircleId([0x31; 16]);
        let host_user = UserId([0x21; 16]);
        let peer_user = UserId([0x22; 16]);
        let host_dev = DeviceId([0xE1; 16]);
        let peer_dev = DeviceId([0xE2; 16]);

        let snap = make_test_snapshot(team_id, host_user, host_dev, peer_user, peer_dev, None);
        storage
            .save_team_circle_snapshot(&snap, TeamRole::Host)
            .unwrap();

        // 1. Atomic rollback when an item fails path validation -> ZERO orphan team_dispatches row!
        let bad_did = DispatchId(Uuid::now_v7());
        let bad_row = TeamDispatchRow {
            dispatch_id: bad_did,
            batch_id: None,
            team_circle_id: team_id,
            direction: TeamDispatchDirection::Incoming,
            sender_user_id: peer_user,
            sender_user_name: "Maya Lin".into(),
            sender_device_id: peer_dev,
            sender_device_name: "Maya MacBook".into(),
            recipient_user_id: host_user,
            recipient_user_name: "Prabesh".into(),
            recipient_device_id: host_dev,
            recipient_device_name: "PraBookPro".into(),
            status: TeamDispatchStatus::AwaitingConsent,
            note: None,
            total_items: 1,
            accepted_items: 0,
            total_bytes: 64,
            transferred_bytes: 0,
            aggregate_blake3: None,
            error_reason: None,
            expires_at_ms: Some(50_000),
            created_at_ms: 2_000,
            updated_at_ms: 2_000,
        };
        let bad_item_id = Uuid::now_v7();
        let bad_item = TeamDispatchItemRow {
            dispatch_id: bad_did,
            item_index: 0,
            team_item_id: bad_item_id,
            source_paste_id: None,
            primary_type: PasteType::File,
            title_preview: "escape".into(),
            content_hash: [0x11; 32],
            blob_hash: None,
            total_size_bytes: 64,
            sender_overridden_secret: false,
            decision: TeamDispatchItemDecision::Pending,
            verified_blake3: None,
            summary: TeamOfferItemSummary {
                item_index: 0,
                team_item_id: bad_item_id,
                primary_type: PasteType::File,
                title_preview: "escape".into(),
                content_hash: [0x11; 32],
                total_size_bytes: 64,
                is_code_snippet: false,
                code_language: None,
                color_info: None,
                thumbnail_bytes: None,
                file_names: vec!["../escape.txt".into()],
                marked_sensitive: false,
            },
        };
        assert!(storage
            .insert_team_dispatch_with_items(&bad_row, &[bad_item], None)
            .is_err());
        assert!(
            storage.get_team_dispatch(bad_did).unwrap().is_none(),
            "atomic rollback must leave ZERO orphan team_dispatches row"
        );
        assert!(storage.list_dispatch_items(bad_did).unwrap().is_empty());

        // 2. Valid atomic insert + incoming pending recovery + outgoing 'offering' recovery!
        let inc_did = DispatchId(Uuid::now_v7());
        let mut inc_row = bad_row.clone();
        inc_row.dispatch_id = inc_did;
        let inc_item_id = Uuid::now_v7();
        let inc_item = TeamDispatchItemRow {
            dispatch_id: inc_did,
            item_index: 0,
            team_item_id: inc_item_id,
            source_paste_id: None,
            primary_type: PasteType::Text,
            title_preview: "hello".into(),
            content_hash: [0x22; 32],
            blob_hash: None,
            total_size_bytes: 5,
            sender_overridden_secret: false,
            decision: TeamDispatchItemDecision::Pending,
            verified_blake3: None,
            summary: TeamOfferItemSummary {
                item_index: 0,
                team_item_id: inc_item_id,
                primary_type: PasteType::Text,
                title_preview: "hello".into(),
                content_hash: [0x22; 32],
                total_size_bytes: 5,
                is_code_snippet: false,
                code_language: None,
                color_info: None,
                thumbnail_bytes: None,
                file_names: vec![],
                marked_sensitive: false,
            },
        };
        storage
            .insert_team_dispatch_with_items(&inc_row, &[inc_item], None)
            .unwrap();
        let pending_inc = storage.list_pending_incoming_dispatches(3_000).unwrap();
        assert_eq!(pending_inc.len(), 1);
        assert_eq!(pending_inc[0].dispatch_id, inc_did);

        // A stale map entry can never overwrite a decision that already won.
        let choice = TeamConsentDecision::AcceptSubset {
            accepted_indices: vec![0],
        };
        assert!(storage
            .decide_team_offer(inc_did, &choice, true, 3_000)
            .unwrap());
        assert!(!storage
            .decide_team_offer(inc_did, &TeamConsentDecision::AcceptAll, false, 3_001)
            .unwrap());
        assert_eq!(
            storage.team_consent(inc_did).unwrap(),
            Some((choice.clone(), false))
        );
        assert_eq!(
            storage.pending_team_responses(3_001).unwrap(),
            vec![(inc_did, peer_dev)]
        );
        assert!(storage
            .list_pending_incoming_dispatches(3_001)
            .unwrap()
            .is_empty());
        assert!(storage.pending_team_responses(50_000).unwrap().is_empty());
        assert!(!storage.team_response_confirmed(inc_did).unwrap());
        storage.mark_team_response_delivered(inc_did).unwrap();
        assert!(storage.pending_team_responses(3_001).unwrap().is_empty());
        assert!(storage.team_response_confirmed(inc_did).unwrap());

        let out_did = DispatchId(Uuid::now_v7());
        let mut out_row = inc_row.clone();
        out_row.dispatch_id = out_did;
        out_row.direction = TeamDispatchDirection::Outgoing;
        out_row.status = TeamDispatchStatus::Offering;
        out_row.sender_user_id = host_user;
        out_row.sender_device_id = host_dev;
        out_row.recipient_user_id = peer_user;
        out_row.recipient_device_id = peer_dev;
        storage.insert_team_dispatch(&out_row).unwrap();
        assert!(storage
            .list_all_queued_offline_dispatches(3_000)
            .unwrap()
            .iter()
            .any(|r| r.dispatch_id == out_did));
        assert!(storage
            .list_queued_offline_dispatches(peer_dev, 3_000)
            .unwrap()
            .iter()
            .any(|r| r.dispatch_id == out_did));
        assert!(storage
            .list_recoverable_outgoing_dispatches(3_000)
            .unwrap()
            .iter()
            .any(|r| r.dispatch_id == out_did));

        // Simulate a crash between response FIN and the consent waiter waking.
        storage
            .update_team_dispatch_status(out_did, TeamDispatchStatus::AwaitingConsent, None, 3_001)
            .unwrap();
        let record = |peer, decision: &TeamConsentDecision| {
            storage
                .record_peer_consent(out_did, team_id, peer, decision, 3_002)
                .unwrap()
        };
        assert_eq!(record(host_dev, &choice), PeerConsentOutcome::Rejected);
        assert_eq!(record(peer_dev, &choice), PeerConsentOutcome::Recorded);
        assert_eq!(record(peer_dev, &choice), PeerConsentOutcome::Duplicate);
        assert_eq!(record(host_dev, &choice), PeerConsentOutcome::Rejected);
        assert_eq!(
            record(peer_dev, &TeamConsentDecision::AcceptAll),
            PeerConsentOutcome::Rejected
        );
        storage.recover_team_consents(host_dev, 3_003).unwrap();
        assert_eq!(
            storage.team_consent(out_did).unwrap(),
            Some((choice, false))
        );
        assert_eq!(
            storage.list_all_queued_offline_dispatches(3_004).unwrap()[0].dispatch_id,
            out_did
        );
        storage.update_team_dispatch_status(out_did, TeamDispatchStatus::Cancelled, None, 3_005).unwrap();
        let saved = storage.team_consent(out_did).unwrap().unwrap().0;
        assert_eq!(record(peer_dev, &saved), PeerConsentOutcome::Closed);
        assert_eq!(record(host_dev, &saved), PeerConsentOutcome::Rejected);
    }

    #[test]
    fn legacy_team_dispatches_migration_adds_last_attempt_ms() {
        let conn = Connection::open_in_memory().unwrap();
        // Simulate a legacy DB created before `last_attempt_ms` existed.
        conn.execute_batch(
            "CREATE TABLE team_dispatches (
                dispatch_id TEXT PRIMARY KEY,
                batch_id TEXT,
                team_circle_id TEXT NOT NULL,
                direction TEXT NOT NULL,
                sender_user_id TEXT NOT NULL,
                sender_user_name TEXT NOT NULL,
                sender_device_id TEXT NOT NULL,
                sender_device_name TEXT NOT NULL,
                recipient_user_id TEXT NOT NULL,
                recipient_user_name TEXT NOT NULL,
                recipient_device_id TEXT NOT NULL,
                recipient_device_name TEXT NOT NULL,
                status TEXT NOT NULL,
                note TEXT,
                total_items INTEGER NOT NULL,
                accepted_items INTEGER NOT NULL DEFAULT 0,
                total_bytes INTEGER NOT NULL,
                transferred_bytes INTEGER NOT NULL DEFAULT 0,
                aggregate_blake3 BLOB,
                error_reason TEXT,
                expires_at_ms INTEGER,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );",
        )
        .unwrap();
        init_team_schema(&conn).unwrap();
        let cols: Vec<String> = conn
            .prepare("PRAGMA table_info(team_dispatches)")
            .unwrap()
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(cols.iter().any(|c| c == "last_attempt_ms"));
        // Idempotent second run succeeds cleanly.
        init_team_schema(&conn).unwrap();
    }

    #[test]
    fn upgrade_queues_cancellations_and_keeps_existing_rows() {
        let conn = Connection::open_in_memory().unwrap();
        init_team_schema(&conn).unwrap();
        // The state an earlier release left behind.
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             DROP TABLE team_farewells;
             DROP TRIGGER queue_team_dispatch_closure;
             CREATE TRIGGER queue_team_dispatch_closure
             AFTER UPDATE OF status ON team_dispatches
             WHEN NEW.direction='outgoing' AND NEW.status='failed'
             BEGIN
                 INSERT OR IGNORE INTO team_dispatch_closures(dispatch_id) VALUES (NEW.dispatch_id);
             END;",
        ).unwrap();
        for (id, status) in [("open", "awaiting_consent"), ("old", "cancelled"), ("lost", "streaming")] {
            conn.execute(
                "INSERT INTO team_dispatches(dispatch_id, team_circle_id, direction, sender_user_id,
                    sender_user_name, sender_device_id, sender_device_name, recipient_user_id,
                    recipient_user_name, recipient_device_id, recipient_device_name, status,
                    total_items, total_bytes, created_at_ms, updated_at_ms)
                 VALUES (?1, 't', 'outgoing', 'u', 'U', 'd', 'D', 'v', 'V', 'e', 'E', ?2, 1, 1, 1, 1)",
                [id, status],
            ).unwrap();
        }
        let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        init_team_schema(&conn).unwrap();
        assert_eq!(count("SELECT COUNT(*) FROM team_dispatch_closures WHERE dispatch_id='old'"), 1);
        // Once the recipient knows, a restart does not bring it back.
        conn.execute("DELETE FROM team_dispatch_closures", []).unwrap();
        init_team_schema(&conn).unwrap();
        assert_eq!(count("SELECT COUNT(*) FROM team_dispatches"), 3);
        assert_eq!(count("SELECT COUNT(*) FROM team_farewells"), 0);
        conn.execute("UPDATE team_dispatches SET status='cancelled' WHERE dispatch_id='open'", []).unwrap();
        conn.execute("UPDATE team_dispatches SET status='failed' WHERE dispatch_id='lost'", []).unwrap();
        assert_eq!(count("SELECT COUNT(*) FROM team_dispatch_closures WHERE dispatch_id IN ('open','lost')"), 2);
        assert_eq!(count("SELECT COUNT(*) FROM team_dispatch_closures"), 2);
    }

    #[test]
    fn inbox_shows_everything_readable_and_never_replaces_an_item() {
        let storage = Storage::open_in_memory(&[0x31; 32]).unwrap();
        let team = TeamCircleId([1; 16]);
        let (me, peer) = (UserId([1; 16]), UserId([2; 16]));
        let (my_device, peer_device) = (DeviceId([1; 16]), DeviceId([2; 16]));
        storage.save_team_circle_snapshot(
            &make_test_snapshot(team, me, my_device, peer, peer_device, None), TeamRole::Host,
        ).unwrap();
        let dispatches = [DispatchId(Uuid::now_v7()), DispatchId(Uuid::now_v7())];
        for id in dispatches {
            storage.insert_team_dispatch(&TeamDispatchRow {
                dispatch_id: id,
                batch_id: None,
                team_circle_id: team,
                direction: TeamDispatchDirection::Incoming,
                sender_user_id: peer,
                sender_user_name: "Peer".into(),
                sender_device_id: peer_device,
                sender_device_name: "Peer".into(),
                recipient_user_id: me,
                recipient_user_name: "Me".into(),
                recipient_device_id: my_device,
                recipient_device_name: "Me".into(),
                status: TeamDispatchStatus::AcceptedVerified,
                note: None,
                total_items: 1,
                accepted_items: 1,
                total_bytes: 1,
                transferred_bytes: 1,
                aggregate_blake3: None,
                error_reason: None,
                expires_at_ms: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            }).unwrap();
        }
        let item = |id: Uuid, dispatch_id, text: &str| {
            let hash = *blake3::hash(text.as_bytes()).as_bytes();
            TeamInboxItemRow {
                team_item_id: id,
                dispatch_id,
                team_circle_id: team,
                sender_user_id: peer,
                sender_user_name: "Peer".into(),
                sender_device_name: "Peer".into(),
                primary_type: PasteType::Text,
                title_preview: text.into(),
                content_hash: hash,
                total_size_bytes: text.len() as u64,
                marked_sensitive: false,
                is_read: false,
                is_dismissed: false,
                promoted_paste_id: None,
                saved_file_dir: None,
                expires_at_ms: None,
                received_at_ms: 1,
                payload: TeamItemPayload {
                    item_index: 0,
                    team_item_id: id,
                    primary_type: PasteType::Text,
                    content_hash: hash,
                    representations: vec![],
                    is_code_snippet: false,
                    code_language: None,
                    color_info: None,
                    ocr_text: None,
                    total_size_bytes: text.len() as u64,
                },
            }
        };
        let ids: Vec<_> = (0..230).map(|_| Uuid::now_v7()).collect();
        for id in &ids {
            storage.insert_team_inbox_item(&item(*id, dispatches[0], "first"), "Team").unwrap();
        }
        assert_eq!(storage.all_team_inbox_items(Some(team), 5).unwrap().len(), 230);

        // One damaged row does not hide the others.
        storage.with_conn(|conn| {
            conn.execute("UPDATE team_inbox_items SET payload_cbor = x'ff' WHERE team_item_id = ?1",
                [ids[3].to_string()])?;
            Ok(())
        }).unwrap();
        assert_eq!(storage.all_team_inbox_items(Some(team), 5).unwrap().len(), 229);

        // A later delivery cannot take over the id of an item that is here.
        assert!(storage.team_item_ids_in_use(dispatches[1], &[ids[0]]).unwrap());
        assert!(!storage.team_item_ids_in_use(dispatches[0], &[ids[0]]).unwrap());
        assert!(!storage.team_item_ids_in_use(dispatches[1], &[Uuid::now_v7()]).unwrap());
        assert!(storage.insert_team_inbox_item(&item(ids[0], dispatches[1], "second"), "Team").is_err());
        assert_eq!(storage.get_team_inbox_item(ids[0]).unwrap().unwrap().title_preview, "first");
    }

    #[test]
    fn a_farewell_is_kept_for_offline_members_until_it_expires() {
        let storage = Storage::open_in_memory(&[0x32; 32]).unwrap();
        let team = TeamCircleId([1; 16]);
        let snapshot = make_test_snapshot(
            team, UserId([1; 16]), DeviceId([1; 16]), UserId([2; 16]), DeviceId([2; 16]), None,
        );
        assert!(storage.team_farewell(team, 5).unwrap().is_none());
        storage.save_team_farewell(team, &snapshot.epoch_chain, 5).unwrap();
        assert_eq!(storage.team_farewell(team, 6).unwrap().unwrap(), snapshot.epoch_chain);
        assert!(storage.team_farewell(team, 5 + TEAM_FAREWELL_MS).unwrap().is_none());
    }
}
