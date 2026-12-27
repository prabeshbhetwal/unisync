//! Stateful, user-paced, strictly local in-memory FIFO/LIFO Paste Stack (`PasteStackState`).
//!
//! Replaces the legacy `920ms` blind `paste_sequential` sleep loop (`CD-07`) with zero-focus
//! sequential pasting driven by `Paste Next` (and optional guarded experimental `Auto-Pop on
//! Cmd/Ctrl+V` per `CD-15`). Queue membership never syncs over CRDT or mutates clipboard history.
//!
//! Note: `apps/desktop/src-tauri/Cargo.toml` enables only `uuid = { features = ["v7"] }` (without
//! `uuid/serde`). All serialized DTOs represent UUIDs as strings (or via a local custom helper) so
//! this module compiles cleanly without the `uuid/serde` feature.

#![allow(dead_code)]

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::time::{SystemTime, UNIX_EPOCH};
use unisync_protocol::PasteRecord;
use uuid::Uuid;

/// Current Unix epoch time in milliseconds (`i64`) for Paste Stack activity and undo windows.
pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Duration of the single-slot `Undo Last Pop` window (`10s`).
pub const UNDO_WINDOW_MS: i64 = 10_000;

/// Inactivity timeout after which experimental `Auto-Pop on Cmd/Ctrl+V` automatically disarms (`30s`).
pub const AUTO_POP_IDLE_DISARM_MS: i64 = 30_000;

mod uuid_as_string {
    use serde::{de, Deserialize, Deserializer, Serializer};
    use uuid::Uuid;

    pub fn serialize<S>(id: &Uuid, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&id.to_string())
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Uuid, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Uuid::parse_str(&raw).map_err(de::Error::custom)
    }
}

/// Pop ordering of the sequential Paste Stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PasteStackMode {
    /// First In, First Out (default for multi-field form filling).
    #[default]
    Fifo,
    /// Last In, First Out (stack pop order).
    Lifo,
}

impl PasteStackMode {
    /// Returns the opposite queue mode (`Fifo <-> Lifo`).
    pub fn flipped(self) -> Self {
        match self {
            Self::Fifo => Self::Lifo,
            Self::Lifo => Self::Fifo,
        }
    }
}

/// Ephemeral local metadata for an item queued inside [`PasteStackState`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasteStackEntry {
    #[serde(with = "uuid_as_string")]
    pub item_id: Uuid,
    pub preview_label: String,
    pub is_otp: bool,
    pub expires_at_ms: Option<i64>,
    pub is_concealed: bool,
}

impl PasteStackEntry {
    /// Returns `true` if this entry is a 2FA OTP whose expiration timestamp has elapsed.
    pub fn is_expired_otp(&self, now_ms: i64) -> bool {
        self.is_otp && self.expires_at_ms.is_some_and(|exp| now_ms >= exp)
    }
}

/// Result of attempting to enqueue a single item into [`PasteStackState`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum EnqueueOutcome {
    Enqueued {
        /// 1-based position in the active pop order (`1` = next to pop).
        position: usize,
        queue_len: usize,
    },
    AlreadyQueued {
        /// Existing 1-based position in the active pop order.
        position: usize,
    },
    RejectedConcealed,
    RejectedExpiredOtp,
    IgnoredNotArmed,
}

/// Result of toggling an item's membership in [`PasteStackState`] (`Cmd/Ctrl+E`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ToggleItemOutcome {
    Enqueued {
        position: usize,
        queue_len: usize,
    },
    Dequeued {
        queue_len: usize,
    },
    RejectedConcealed,
    RejectedExpiredOtp,
}

/// Summary of seeding [`PasteStackState`] from a Quick Shelf / Main Split selection (`Cmd/Ctrl+Shift+E`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchLoadOutcome {
    pub loaded: usize,
    pub rejected_concealed: usize,
    pub rejected_expired_otps: usize,
    pub skipped_duplicates: usize,
    pub armed: bool,
}

/// Result of popping the next item from [`PasteStackState`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PopOutcome {
    Popped {
        entry: PasteStackEntry,
        remaining: usize,
        skipped_expired_otps: usize,
        auto_disarmed: bool,
    },
    Empty {
        skipped_expired_otps: usize,
        auto_disarmed: bool,
    },
}

/// Result of attempting to undo the most recent pop within [`UNDO_WINDOW_MS`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum UndoOutcome {
    Restored {
        entry: PasteStackEntry,
        queue_len: usize,
        rearmed: bool,
    },
    Expired,
    NothingToUndo,
}

/// Serializable queue row DTO for WebView rendering (uses `String` IDs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasteStackSnapshotItem {
    pub item_id: String,
    pub preview_label: String,
    /// 1-based pop order (`1` = next to pop).
    pub position: usize,
    pub is_otp: bool,
    pub expires_at_ms: Option<i64>,
}

/// Point-in-time serializable snapshot of [`PasteStackState`] for Copied Stack and `ambient-hud`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasteStackSnapshot {
    pub armed: bool,
    pub mode: PasteStackMode,
    pub auto_pop_experimental: bool,
    pub len: usize,
    /// Queued items ordered in exact pop order (`items[0]` is next to pop).
    pub items: Vec<PasteStackSnapshotItem>,
    pub next_item_id: Option<String>,
    pub next_preview_label: Option<String>,
    pub can_undo: bool,
    pub undo_remaining_ms: Option<i64>,
    pub last_popped_item_id: Option<String>,
    pub last_popped_preview_label: Option<String>,
    pub auto_pop_idle_remaining_ms: Option<i64>,
}

/// Optional rich display metadata retained alongside a [`PasteStackEntry`] for frontend DTO rendering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasteStackItemMeta {
    pub primary_type: String,
    pub origin_device_name: String,
    pub enqueued_at_ms: i64,
}

impl PasteStackItemMeta {
    pub fn default_at(enqueued_at_ms: i64) -> Self {
        Self {
            primary_type: "Text".to_string(),
            origin_device_name: "This Device".to_string(),
            enqueued_at_ms,
        }
    }
}

/// Frontend-exact item DTO matching `PasteStackItemDto` in `apps/desktop/src/types.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasteStackItemDto {
    pub item_id: String,
    pub preview_text: String,
    pub primary_type: String,
    pub origin_device_name: String,
    pub is_otp: bool,
    #[serde(default)]
    pub expires_at_ms: Option<i64>,
    pub enqueued_at_ms: i64,
}

/// Frontend-exact state DTO matching `PasteStackStateDto` in `apps/desktop/src/types.ts`.
///
/// Note: `items` is emitted in **enqueue order** (oldest first) so the frontend can resolve
/// `items[0]` in FIFO mode and `items[items.length - 1]` in LIFO mode consistently across
/// `CopiedStack`, `QuickShelf`, and `AmbientHud`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasteStackStateDto {
    pub armed: bool,
    pub mode: PasteStackMode,
    pub items: Vec<PasteStackItemDto>,
    pub can_undo_last_pop: bool,
    #[serde(default)]
    pub last_popped_item: Option<PasteStackItemDto>,
    #[serde(default)]
    pub last_popped_at_ms: Option<i64>,
    pub auto_pop_experimental: bool,
}

/// Frontend-exact return payload matching `api.pasteStackNext` in `apps/desktop/src/api.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasteStackPopResultDto {
    pub popped: Option<PasteStackItemDto>,
    pub state: PasteStackStateDto,
    pub outcome: PasteStackPasteOutcome,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PasteStackPasteOutcome {
    Empty,
    Pasted,
    CopiedOnly,
    Missing,
}

/// Converts a protocol [`PasteRecord`] into a [`PasteStackEntry`] + [`PasteStackItemMeta`] pair.
pub fn paste_entry_from_record(
    record: &PasteRecord,
    origin_device_name: impl Into<String>,
    enqueued_at_ms: i64,
    is_concealed: bool,
) -> (PasteStackEntry, PasteStackItemMeta) {
    let preview_label = record
        .plain_text_preview()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            record
                .representations
                .iter()
                .find_map(|r| r.blob_ref.as_ref().and_then(|b| b.file_name.clone()))
        })
        .unwrap_or_else(|| format!("{:?}", record.primary_type));
    let entry = PasteStackEntry {
        item_id: record.id,
        preview_label,
        is_otp: record.otp_info.is_some(),
        expires_at_ms: record.expires_at_ms.and_then(|ms| i64::try_from(ms).ok()),
        is_concealed,
    };
    let meta = PasteStackItemMeta {
        primary_type: format!("{:?}", record.primary_type),
        origin_device_name: origin_device_name.into(),
        enqueued_at_ms,
    };
    (entry, meta)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LastPopped {
    entry: PasteStackEntry,
    meta: PasteStackItemMeta,
    popped_at_ms: i64,
}

/// Strictly local, in-memory sequential Paste Stack state machine.
#[derive(Debug, Clone, Default)]
pub struct PasteStackState {
    armed: bool,
    mode: PasteStackMode,
    entries: VecDeque<PasteStackEntry>,
    item_meta: HashMap<Uuid, PasteStackItemMeta>,
    last_popped: Option<LastPopped>,
    compact_previews: bool,
    auto_pop_experimental: bool,
    last_activity_ms: Option<i64>,
}

impl PasteStackState {
    /// Creates a new idle, disarmed FIFO Paste Stack.
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_armed(&self) -> bool {
        self.armed
    }

    pub fn mode(&self) -> PasteStackMode {
        self.mode
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn contains(&self, item_id: Uuid) -> bool {
        self.entries.iter().any(|entry| entry.item_id == item_id)
    }

    pub fn is_auto_pop_experimental(&self) -> bool {
        self.auto_pop_experimental
    }

    /// Returns `true` when experimental `Auto-Pop on Cmd/Ctrl+V` is actively armed with items.
    pub fn is_auto_pop_active(&self) -> bool {
        self.armed && self.auto_pop_experimental && !self.entries.is_empty()
    }

    /// Arms the Paste Stack for live copy-capture and sequential pasting.
    pub fn arm(&mut self, now_ms: i64) {
        self.armed = true;
        self.last_activity_ms = Some(now_ms);
    }

    /// Disarms live copy-capture and immediately releases experimental Auto-Pop.
    pub fn disarm(&mut self) {
        self.armed = false;
        self.auto_pop_experimental = false;
        self.last_activity_ms = None;
    }

    /// Toggles the armed state and returns the resulting `armed` value.
    pub fn toggle_armed(&mut self, now_ms: i64) -> bool {
        if self.armed {
            self.disarm();
            false
        } else {
            self.arm(now_ms);
            true
        }
    }

    /// Sets queue pop order (`Fifo` or `Lifo`).
    pub fn set_mode(&mut self, mode: PasteStackMode) {
        self.mode = mode;
    }

    /// Flips between `Fifo` and `Lifo`, returning the newly active mode.
    pub fn flip_mode(&mut self) -> PasteStackMode {
        self.mode = self.mode.flipped();
        self.mode
    }

    /// Explicitly enqueues an item (e.g., via `Cmd/Ctrl+E` in Copied Stack).
    ///
    /// Automatically arms the stack on valid items, rejects concealed passwords and expired OTPs
    /// without side effects, and deduplicates existing entries.
    pub fn enqueue(&mut self, entry: PasteStackEntry, now_ms: i64) -> EnqueueOutcome {
        self.enqueue_with_meta(entry, PasteStackItemMeta::default_at(now_ms), now_ms)
    }

    /// Explicitly enqueues an item along with rich frontend display metadata.
    pub fn enqueue_with_meta(
        &mut self,
        entry: PasteStackEntry,
        meta: PasteStackItemMeta,
        now_ms: i64,
    ) -> EnqueueOutcome {
        if entry.is_concealed {
            return EnqueueOutcome::RejectedConcealed;
        }
        if entry.is_expired_otp(now_ms) {
            return EnqueueOutcome::RejectedExpiredOtp;
        }
        if let Some(position) = self.queue_position(entry.item_id) {
            self.armed = true;
            self.last_activity_ms = Some(now_ms);
            return EnqueueOutcome::AlreadyQueued { position };
        }

        let item_id = entry.item_id;
        self.entries.push_back(entry);
        self.item_meta.insert(item_id, meta);
        self.armed = true;
        self.last_activity_ms = Some(now_ms);

        let position = self.queue_position(item_id).unwrap_or(self.entries.len());
        EnqueueOutcome::Enqueued {
            position,
            queue_len: self.entries.len(),
        }
    }

    /// Appends an item captured from the live OS clipboard observer.
    ///
    /// Only appends while armed; enforces the concealed-password guard, expired-OTP guard, and
    /// deduplication.
    pub fn enqueue_from_live_capture(
        &mut self,
        entry: PasteStackEntry,
        now_ms: i64,
    ) -> EnqueueOutcome {
        self.enqueue_from_live_capture_with_meta(
            entry,
            PasteStackItemMeta::default_at(now_ms),
            now_ms,
        )
    }

    /// Appends an item captured from the live OS clipboard observer along with rich metadata.
    pub fn enqueue_from_live_capture_with_meta(
        &mut self,
        entry: PasteStackEntry,
        meta: PasteStackItemMeta,
        now_ms: i64,
    ) -> EnqueueOutcome {
        if !self.armed {
            return EnqueueOutcome::IgnoredNotArmed;
        }
        if entry.is_concealed {
            return EnqueueOutcome::RejectedConcealed;
        }
        if entry.is_expired_otp(now_ms) {
            return EnqueueOutcome::RejectedExpiredOtp;
        }
        if let Some(position) = self.queue_position(entry.item_id) {
            self.last_activity_ms = Some(now_ms);
            return EnqueueOutcome::AlreadyQueued { position };
        }

        let item_id = entry.item_id;
        self.entries.push_back(entry);
        self.item_meta.insert(item_id, meta);
        self.last_activity_ms = Some(now_ms);

        let position = self.queue_position(item_id).unwrap_or(self.entries.len());
        EnqueueOutcome::Enqueued {
            position,
            queue_len: self.entries.len(),
        }
    }

    /// Seeds the Paste Stack from a multi-item selection (`Load to Paste Stack` from Quick Shelf
    /// or Main Split).
    ///
    /// Replaces any prior queue entries, filters out concealed items, expired OTPs, and duplicates,
    /// and arms the stack if at least one valid item was loaded (otherwise disarms cleanly).
    pub fn load_batch<I>(&mut self, entries: I, now_ms: i64) -> BatchLoadOutcome
    where
        I: IntoIterator<Item = PasteStackEntry>,
    {
        self.load_batch_with_meta(
            entries
                .into_iter()
                .map(|entry| (entry, PasteStackItemMeta::default_at(now_ms))),
            now_ms,
        )
    }

    /// Seeds the Paste Stack from a multi-item selection with rich frontend metadata per entry.
    pub fn load_batch_with_meta<I>(&mut self, entries: I, now_ms: i64) -> BatchLoadOutcome
    where
        I: IntoIterator<Item = (PasteStackEntry, PasteStackItemMeta)>,
    {
        self.entries.clear();
        self.item_meta.clear();
        self.last_popped = None;
        self.auto_pop_experimental = false;

        let mut loaded = 0usize;
        let mut rejected_concealed = 0usize;
        let mut rejected_expired_otps = 0usize;
        let mut skipped_duplicates = 0usize;

        for (entry, meta) in entries {
            if entry.is_concealed {
                rejected_concealed += 1;
                continue;
            }
            if entry.is_expired_otp(now_ms) {
                rejected_expired_otps += 1;
                continue;
            }
            if self.contains(entry.item_id) {
                skipped_duplicates += 1;
                continue;
            }
            let id = entry.item_id;
            self.entries.push_back(entry);
            self.item_meta.insert(id, meta);
            loaded += 1;
        }

        if loaded > 0 {
            self.armed = true;
            self.last_activity_ms = Some(now_ms);
        } else {
            self.armed = false;
            self.last_activity_ms = None;
        }

        BatchLoadOutcome {
            loaded,
            rejected_concealed,
            rejected_expired_otps,
            skipped_duplicates,
            armed: self.armed,
        }
    }

    /// Removes `item_id` from the queue, returning `true` if it was present.
    ///
    /// Releases experimental Auto-Pop immediately if removing the item empties the queue.
    pub fn dequeue(&mut self, item_id: Uuid) -> bool {
        let Some(idx) = self.entries.iter().position(|entry| entry.item_id == item_id) else {
            return false;
        };
        self.entries.remove(idx);
        self.item_meta.remove(&item_id);
        if self.entries.is_empty() {
            self.auto_pop_experimental = false;
        }
        true
    }

    /// Toggles `entry` in or out of the queue (`Cmd/Ctrl+E` in Quick Copied Stack).
    pub fn toggle_item(&mut self, entry: PasteStackEntry, now_ms: i64) -> ToggleItemOutcome {
        if self.dequeue(entry.item_id) {
            if self.armed {
                self.last_activity_ms = Some(now_ms);
            }
            return ToggleItemOutcome::Dequeued {
                queue_len: self.entries.len(),
            };
        }

        match self.enqueue(entry, now_ms) {
            EnqueueOutcome::Enqueued {
                position,
                queue_len,
            } => ToggleItemOutcome::Enqueued {
                position,
                queue_len,
            },
            EnqueueOutcome::AlreadyQueued { position } => ToggleItemOutcome::Enqueued {
                position,
                queue_len: self.entries.len(),
            },
            EnqueueOutcome::RejectedConcealed => ToggleItemOutcome::RejectedConcealed,
            EnqueueOutcome::RejectedExpiredOtp => ToggleItemOutcome::RejectedExpiredOtp,
            EnqueueOutcome::IgnoredNotArmed => ToggleItemOutcome::RejectedConcealed,
        }
    }

    /// Clears all queued items and undo buffer, disarming the stack and Auto-Pop completely.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.item_meta.clear();
        self.last_popped = None;
        self.armed = false;
        self.auto_pop_experimental = false;
        self.last_activity_ms = None;
    }

    /// Pops the next valid item in the active mode (`Fifo` front / `Lifo` back).
    ///
    /// Automatically skips expired 2FA OTPs (reporting `skipped_expired_otps`), stores the popped
    /// item in the 10-second `undo_last_pop` buffer, and auto-disarms cleanly when the queue
    /// becomes empty.
    pub fn pop_next(&mut self, now_ms: i64) -> PopOutcome {
        let mut skipped_expired_otps = 0usize;

        while let Some(candidate) = match self.mode {
            PasteStackMode::Fifo => self.entries.pop_front(),
            PasteStackMode::Lifo => self.entries.pop_back(),
        } {
            let candidate_meta = self
                .item_meta
                .remove(&candidate.item_id)
                .unwrap_or_else(|| PasteStackItemMeta::default_at(now_ms));
            if candidate.is_expired_otp(now_ms) {
                skipped_expired_otps += 1;
                continue;
            }

            let remaining = self.entries.len();
            let auto_disarmed = if remaining == 0 {
                let was_armed = self.armed;
                self.armed = false;
                self.auto_pop_experimental = false;
                self.last_activity_ms = None;
                was_armed
            } else {
                self.last_activity_ms = Some(now_ms);
                false
            };

            self.last_popped = Some(LastPopped {
                entry: candidate.clone(),
                meta: candidate_meta,
                popped_at_ms: now_ms,
            });

            return PopOutcome::Popped {
                entry: candidate,
                remaining,
                skipped_expired_otps,
                auto_disarmed,
            };
        }

        let auto_disarmed = if self.armed || self.auto_pop_experimental {
            self.armed = false;
            self.auto_pop_experimental = false;
            self.last_activity_ms = None;
            true
        } else {
            false
        };

        PopOutcome::Empty {
            skipped_expired_otps,
            auto_disarmed,
        }
    }

    /// Pops the next valid item and returns both the low-level [`PopOutcome`] and the
    /// frontend-exact [`PasteStackPopResultDto`].
    pub fn pop_next_dto(&mut self, now_ms: i64) -> (PopOutcome, PasteStackPopResultDto) {
        let outcome = self.pop_next(now_ms);
        let popped = match &outcome {
            PopOutcome::Popped { entry, .. } => {
                let meta = self
                    .last_popped
                    .as_ref()
                    .filter(|last| last.entry.item_id == entry.item_id)
                    .map(|last| last.meta.clone())
                    .unwrap_or_else(|| PasteStackItemMeta::default_at(now_ms));
                Some(self.build_item_dto(entry, &meta))
            }
            PopOutcome::Empty { .. } => None,
        };
        let state = self.to_state_dto(now_ms);
        let status = if popped.is_some() {
            PasteStackPasteOutcome::Pasted
        } else {
            PasteStackPasteOutcome::Empty
        };
        (
            outcome,
            PasteStackPopResultDto {
                popped,
                state,
                outcome: status,
                message: None,
            },
        )
    }

    pub fn next_unexpired(&self, now_ms: i64) -> Option<PasteStackEntry> {
        let is_valid = |entry: &&PasteStackEntry| !entry.is_expired_otp(now_ms);
        match self.mode {
            PasteStackMode::Fifo => self.entries.iter().find(is_valid),
            PasteStackMode::Lifo => self.entries.iter().rev().find(is_valid),
        }
        .cloned()
    }

    pub fn prune_expired(&mut self, now_ms: i64) -> bool {
        let previous_len = self.entries.len();
        self.entries.retain(|entry| {
            if entry.is_expired_otp(now_ms) {
                self.item_meta.remove(&entry.item_id);
                false
            } else {
                true
            }
        });
        let removed = self.entries.len() != previous_len;
        if removed && self.entries.is_empty() {
            self.disarm();
        }
        removed
    }

    /// Commits exactly the entry that was pasted, even if a copy or mode change
    /// moved the head of this queue while the clipboard operation was in flight.
    pub fn finish_paste(
        &mut self,
        expected: &PasteStackEntry,
        now_ms: i64,
    ) -> PasteStackPopResultDto {
        let popped = self
            .entries
            .iter()
            .position(|entry| entry == expected)
            .map(|index| {
                let entry = self
                    .entries
                    .remove(index)
                    .expect("index came from this queue");
                let meta = self
                    .item_meta
                    .remove(&entry.item_id)
                    .unwrap_or_else(|| PasteStackItemMeta::default_at(now_ms));
                let dto = self.build_item_dto(&entry, &meta);
                self.last_popped = Some(LastPopped {
                    entry,
                    meta,
                    popped_at_ms: now_ms,
                });
                self.prune_expired(now_ms);
                if self.entries.is_empty() {
                    self.disarm();
                } else {
                    self.last_activity_ms = Some(now_ms);
                }
                dto
            });
        PasteStackPopResultDto {
            popped,
            state: self.to_state_dto(now_ms),
            outcome: PasteStackPasteOutcome::Pasted,
            message: None,
        }
    }

    /// Restores the most recently popped item to the next-to-pop position and re-arms the stack
    /// if invoked within [`UNDO_WINDOW_MS`] (`10s`) and the item has not expired.
    pub fn undo_last_pop(&mut self, now_ms: i64) -> UndoOutcome {
        let Some(last) = self.last_popped.take() else {
            return UndoOutcome::NothingToUndo;
        };

        let elapsed = now_ms.saturating_sub(last.popped_at_ms);
        if elapsed > UNDO_WINDOW_MS || last.entry.is_expired_otp(now_ms) {
            return UndoOutcome::Expired;
        }

        self.entries
            .retain(|existing| existing.item_id != last.entry.item_id);

        match self.mode {
            PasteStackMode::Fifo => self.entries.push_front(last.entry.clone()),
            PasteStackMode::Lifo => self.entries.push_back(last.entry.clone()),
        }
        self.item_meta.insert(last.entry.item_id, last.meta);

        let rearmed = !self.armed;
        self.armed = true;
        self.last_activity_ms = Some(now_ms);

        UndoOutcome::Restored {
            entry: last.entry,
            queue_len: self.entries.len(),
            rearmed,
        }
    }

    /// Peeks at the next item to be popped in the active mode (`Fifo` front / `Lifo` back).
    pub fn peek_next(&self) -> Option<&PasteStackEntry> {
        match self.mode {
            PasteStackMode::Fifo => self.entries.front(),
            PasteStackMode::Lifo => self.entries.back(),
        }
    }

    /// Returns the 1-based badge position of `item_id` matching the active `Fifo`/`Lifo` pop order.
    pub fn queue_position(&self, item_id: Uuid) -> Option<usize> {
        let idx = self.entries.iter().position(|entry| entry.item_id == item_id)?;
        match self.mode {
            PasteStackMode::Fifo => Some(idx + 1),
            PasteStackMode::Lifo => Some(self.entries.len() - idx),
        }
    }

    /// Drains all currently non-expired items in active `Fifo`/`Lifo` pop order (for
    /// `"Paste All Joined…"`), returning `(valid_entries, skipped_expired_otps)` and disarming.
    pub fn drain_valid(&mut self, now_ms: i64) -> (Vec<PasteStackEntry>, usize) {
        let mut valid = Vec::with_capacity(self.entries.len());
        let mut skipped_expired_otps = 0usize;

        while let Some(candidate) = match self.mode {
            PasteStackMode::Fifo => self.entries.pop_front(),
            PasteStackMode::Lifo => self.entries.pop_back(),
        } {
            if candidate.is_expired_otp(now_ms) {
                skipped_expired_otps += 1;
            } else {
                valid.push(candidate);
            }
        }

        self.item_meta.clear();
        self.armed = false;
        self.auto_pop_experimental = false;
        self.last_activity_ms = None;
        (valid, skipped_expired_otps)
    }

    /// Enables or disables experimental `Auto-Pop on Cmd/Ctrl+V` (`CD-15`).
    ///
    /// Enabling requires the Paste Stack to be armed; disabling always succeeds. Returns the
    /// resulting `auto_pop_experimental` state.
    pub fn set_auto_pop_experimental(&mut self, enabled: bool, now_ms: i64) -> bool {
        if !enabled {
            self.auto_pop_experimental = false;
            return false;
        }
        if !self.armed {
            self.auto_pop_experimental = false;
            return false;
        }
        self.auto_pop_experimental = true;
        self.last_activity_ms = Some(now_ms);
        true
    }

    /// Enforces the `30s` inactivity disarm guard for experimental `Auto-Pop on Cmd/Ctrl+V`.
    ///
    /// Returns `true` if experimental Auto-Pop timed out and disarmed the stack.
    pub fn check_auto_pop_idle_timeout(&mut self, now_ms: i64) -> bool {
        if !self.auto_pop_experimental {
            return false;
        }
        let timed_out = match self.last_activity_ms {
            Some(last_ms) => now_ms.saturating_sub(last_ms) >= AUTO_POP_IDLE_DISARM_MS,
            None => true,
        };
        if timed_out {
            self.auto_pop_experimental = false;
            self.armed = false;
            self.last_activity_ms = None;
            return true;
        }
        false
    }

    /// Returns `true` if experimental `Auto-Pop on Cmd/Ctrl+V` MUST be bypassed so native paste
    /// passes through untouched:
    /// - Target window is a password manager (`is_password_manager`)
    /// - Target window is an elevated Administrator process (`is_elevated_admin`)
    /// - Experimental Auto-Pop is not currently active (disabled, disarmed, or queue empty)
    pub fn should_bypass_auto_pop(
        &self,
        is_password_manager: bool,
        is_elevated_admin: bool,
    ) -> bool {
        is_password_manager || is_elevated_admin || !self.is_auto_pop_active()
    }

    /// Produces a frontend-ready serializable snapshot with `String` UUIDs at timestamp `now_ms`.
    pub fn snapshot(&self, now_ms: i64) -> PasteStackSnapshot {
        let items: Vec<PasteStackSnapshotItem> = match self.mode {
            PasteStackMode::Fifo => self
                .entries
                .iter()
                .enumerate()
                .map(|(idx, entry)| PasteStackSnapshotItem {
                    item_id: entry.item_id.to_string(),
                    preview_label: entry.preview_label.clone(),
                    position: idx + 1,
                    is_otp: entry.is_otp,
                    expires_at_ms: entry.expires_at_ms,
                })
                .collect(),
            PasteStackMode::Lifo => self
                .entries
                .iter()
                .rev()
                .enumerate()
                .map(|(idx, entry)| PasteStackSnapshotItem {
                    item_id: entry.item_id.to_string(),
                    preview_label: entry.preview_label.clone(),
                    position: idx + 1,
                    is_otp: entry.is_otp,
                    expires_at_ms: entry.expires_at_ms,
                })
                .collect(),
        };

        let next = self.peek_next();
        let next_item_id = next.map(|entry| entry.item_id.to_string());
        let next_preview_label = next.map(|entry| entry.preview_label.clone());

        let (can_undo, undo_remaining_ms, last_popped_item_id, last_popped_preview_label) =
            match &self.last_popped {
                Some(last) => {
                    let elapsed = now_ms.saturating_sub(last.popped_at_ms);
                    if elapsed <= UNDO_WINDOW_MS && !last.entry.is_expired_otp(now_ms) {
                        (
                            true,
                            Some(UNDO_WINDOW_MS.saturating_sub(elapsed)),
                            Some(last.entry.item_id.to_string()),
                            Some(last.entry.preview_label.clone()),
                        )
                    } else {
                        (false, None, None, None)
                    }
                }
                None => (false, None, None, None),
            };

        let auto_pop_idle_remaining_ms = if self.auto_pop_experimental && self.armed {
            self.last_activity_ms.map(|last_ms| {
                AUTO_POP_IDLE_DISARM_MS
                    .saturating_sub(now_ms.saturating_sub(last_ms))
                    .max(0)
            })
        } else {
            None
        };

        PasteStackSnapshot {
            armed: self.armed,
            mode: self.mode,
            auto_pop_experimental: self.auto_pop_experimental,
            len: self.entries.len(),
            items,
            next_item_id,
            next_preview_label,
            can_undo,
            undo_remaining_ms,
            last_popped_item_id,
            last_popped_preview_label,
            auto_pop_idle_remaining_ms,
        }
    }

    fn build_item_dto(
        &self,
        entry: &PasteStackEntry,
        meta: &PasteStackItemMeta,
    ) -> PasteStackItemDto {
        PasteStackItemDto {
            item_id: entry.item_id.to_string(),
            preview_text: if self.compact_previews {
                let mut chars = entry.preview_label.chars();
                let mut preview: String = chars.by_ref().take(200).collect();
                if chars.next().is_some() {
                    preview.push('…');
                }
                preview
            } else {
                entry.preview_label.clone()
            },
            primary_type: meta.primary_type.clone(),
            origin_device_name: meta.origin_device_name.clone(),
            is_otp: entry.is_otp,
            expires_at_ms: entry.expires_at_ms,
            enqueued_at_ms: meta.enqueued_at_ms,
        }
    }

    /// Produces a frontend-exact [`PasteStackStateDto`] matching `apps/desktop/src/types.ts`.
    pub(crate) fn enable_compact_previews(&mut self) {
        self.compact_previews = true;
    }

    pub fn to_state_dto(&self, now_ms: i64) -> PasteStackStateDto {
        let items = self
            .entries
            .iter()
            .map(|entry| {
                let meta = self
                    .item_meta
                    .get(&entry.item_id)
                    .cloned()
                    .unwrap_or_else(|| PasteStackItemMeta::default_at(now_ms));
                self.build_item_dto(entry, &meta)
            })
            .collect();

        let (can_undo_last_pop, last_popped_item, last_popped_at_ms) = match &self.last_popped {
            Some(last) => {
                let elapsed = now_ms.saturating_sub(last.popped_at_ms);
                if elapsed <= UNDO_WINDOW_MS && !last.entry.is_expired_otp(now_ms) {
                    (
                        true,
                        Some(self.build_item_dto(&last.entry, &last.meta)),
                        Some(last.popped_at_ms),
                    )
                } else {
                    (false, None, None)
                }
            }
            None => (false, None, None),
        };

        PasteStackStateDto {
            armed: self.armed,
            mode: self.mode,
            items,
            can_undo_last_pop,
            last_popped_item,
            last_popped_at_ms,
            auto_pop_experimental: self.auto_pop_experimental,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_entry(id_num: u128, label: &str) -> PasteStackEntry {
        PasteStackEntry {
            item_id: Uuid::from_u128(id_num),
            preview_label: label.to_string(),
            is_otp: false,
            expires_at_ms: None,
            is_concealed: false,
        }
    }

    fn otp_entry(id_num: u128, code: &str, expires_at_ms: i64) -> PasteStackEntry {
        PasteStackEntry {
            item_id: Uuid::from_u128(id_num),
            preview_label: code.to_string(),
            is_otp: true,
            expires_at_ms: Some(expires_at_ms),
            is_concealed: false,
        }
    }

    fn concealed_entry(id_num: u128) -> PasteStackEntry {
        PasteStackEntry {
            item_id: Uuid::from_u128(id_num),
            preview_label: "••••••••".to_string(),
            is_otp: false,
            expires_at_ms: None,
            is_concealed: true,
        }
    }

    #[test]
    fn only_commits_the_entry_actually_pasted() {
        let mut stack = PasteStackState::new();
        let first = text_entry(1, "First");
        let second = text_entry(2, "Second");
        stack.enqueue(first.clone(), 100);
        assert_eq!(stack.next_unexpired(110), Some(first.clone()));
        assert_eq!(stack.peek_next(), Some(&first));
        assert!(stack.to_state_dto(110).last_popped_item.is_none());

        stack.enqueue(second.clone(), 120);
        stack.set_mode(PasteStackMode::Lifo);
        let receipt = stack.finish_paste(&first, 130);
        assert_eq!(receipt.outcome, PasteStackPasteOutcome::Pasted);
        assert_eq!(receipt.popped.unwrap().item_id, first.item_id.to_string());
        assert_eq!(stack.peek_next(), Some(&second));
        assert!(matches!(
            stack.undo_last_pop(140),
            UndoOutcome::Restored { .. }
        ));
    }

    #[test]
    fn paste_next_disarms_after_pruning_an_expired_queue() {
        let mut stack = PasteStackState::new();
        stack.enqueue(otp_entry(1, "123456", 150), 100);
        assert!(stack.is_armed());
        assert!(stack.prune_expired(151));
        assert!(stack.next_unexpired(151).is_none());
        let state = stack.to_state_dto(151);
        assert!(state.items.is_empty());
        assert!(!state.armed);
        assert!(!stack.prune_expired(152));
    }

    #[test]
    fn compact_stack_preview_keeps_the_legacy_contract_until_enabled() {
        let mut stack = PasteStackState::new();
        let large = "美".repeat(500);
        stack.enqueue(text_entry(1, &large), 100);
        assert_eq!(stack.to_state_dto(120).items[0].preview_text, large);
        stack.enable_compact_previews();
        let preview = &stack.to_state_dto(120).items[0].preview_text;
        assert_eq!(preview.chars().count(), 201);
        assert!(preview.ends_with('…'));
    }

    #[test]
    fn fifo_and_lifo_ordering_badges_and_auto_disarm() {
        let mut stack = PasteStackState::new();
        assert!(!stack.is_armed());
        assert_eq!(stack.mode(), PasteStackMode::Fifo);

        let a = text_entry(1, "Name");
        let b = text_entry(2, "Email");
        let c = text_entry(3, "Phone");

        assert_eq!(
            stack.enqueue(a.clone(), 1_000),
            EnqueueOutcome::Enqueued {
                position: 1,
                queue_len: 1
            }
        );
        assert!(stack.is_armed());
        assert_eq!(
            stack.enqueue(b.clone(), 1_100),
            EnqueueOutcome::Enqueued {
                position: 2,
                queue_len: 2
            }
        );
        assert_eq!(
            stack.enqueue(c.clone(), 1_200),
            EnqueueOutcome::Enqueued {
                position: 3,
                queue_len: 3
            }
        );

        // Deduplication preserves original order and returns existing position.
        assert_eq!(
            stack.enqueue(b.clone(), 1_300),
            EnqueueOutcome::AlreadyQueued { position: 2 }
        );
        assert_eq!(stack.len(), 3);

        // FIFO badge positions: A=1, B=2, C=3.
        assert_eq!(stack.peek_next(), Some(&a));
        assert_eq!(stack.queue_position(a.item_id), Some(1));
        assert_eq!(stack.queue_position(b.item_id), Some(2));
        assert_eq!(stack.queue_position(c.item_id), Some(3));

        // Flip to LIFO: C=1, B=2, A=3 without mutating stored entries.
        assert_eq!(stack.flip_mode(), PasteStackMode::Lifo);
        assert_eq!(stack.peek_next(), Some(&c));
        assert_eq!(stack.queue_position(c.item_id), Some(1));
        assert_eq!(stack.queue_position(b.item_id), Some(2));
        assert_eq!(stack.queue_position(a.item_id), Some(3));

        // Pop C in LIFO -> remaining 2, still armed.
        assert_eq!(
            stack.pop_next(2_000),
            PopOutcome::Popped {
                entry: c.clone(),
                remaining: 2,
                skipped_expired_otps: 0,
                auto_disarmed: false,
            }
        );
        assert!(stack.is_armed());

        // Switch back to FIFO -> pop A, then B (last item auto-disarms cleanly!).
        stack.set_mode(PasteStackMode::Fifo);
        assert_eq!(
            stack.pop_next(2_500),
            PopOutcome::Popped {
                entry: a.clone(),
                remaining: 1,
                skipped_expired_otps: 0,
                auto_disarmed: false,
            }
        );
        assert!(stack.is_armed());

        assert_eq!(
            stack.pop_next(3_000),
            PopOutcome::Popped {
                entry: b.clone(),
                remaining: 0,
                skipped_expired_otps: 0,
                auto_disarmed: true,
            }
        );
        assert!(!stack.is_armed());
        assert!(stack.is_empty());
    }

    #[test]
    fn undo_last_pop_within_10s_and_expiry_after_10s() {
        let mut stack = PasteStackState::new();
        let a = text_entry(10, "Alpha");
        let b = text_entry(11, "Beta");
        stack.enqueue(a.clone(), 1_000);
        stack.enqueue(b.clone(), 1_000);

        // Pop Alpha at t=2_000 (FIFO).
        let _ = stack.pop_next(2_000);
        assert_eq!(stack.peek_next(), Some(&b));

        // Undo right at the 10s boundary (t=12_000) restores Alpha to front.
        assert_eq!(
            stack.undo_last_pop(2_000 + UNDO_WINDOW_MS),
            UndoOutcome::Restored {
                entry: a.clone(),
                queue_len: 2,
                rearmed: false,
            }
        );
        assert_eq!(stack.peek_next(), Some(&a));
        assert_eq!(stack.queue_position(a.item_id), Some(1));
        assert_eq!(stack.queue_position(b.item_id), Some(2));

        // Single-slot undo cannot be invoked twice.
        assert_eq!(stack.undo_last_pop(12_001), UndoOutcome::NothingToUndo);

        // Pop both items until auto-disarmed, then undo within 10s re-arms the stack.
        let _ = stack.pop_next(13_000); // Alpha
        let _ = stack.pop_next(14_000); // Beta -> auto-disarmed
        assert!(!stack.is_armed());
        assert_eq!(
            stack.undo_last_pop(20_000),
            UndoOutcome::Restored {
                entry: b.clone(),
                queue_len: 1,
                rearmed: true,
            }
        );
        assert!(stack.is_armed());
        assert_eq!(stack.peek_next(), Some(&b));

        // LIFO undo restores to back (next-to-pop position).
        stack.enqueue(a.clone(), 21_000); // [Beta, Alpha]
        stack.set_mode(PasteStackMode::Lifo);
        let _ = stack.pop_next(22_000); // pops Alpha
        assert_eq!(stack.peek_next(), Some(&b));
        assert_eq!(
            stack.undo_last_pop(25_000),
            UndoOutcome::Restored {
                entry: a.clone(),
                queue_len: 2,
                rearmed: false,
            }
        );
        assert_eq!(stack.peek_next(), Some(&a));

        // After 10_001ms, undo expires cleanly.
        let _ = stack.pop_next(30_000);
        assert_eq!(
            stack.undo_last_pop(30_000 + UNDO_WINDOW_MS + 1),
            UndoOutcome::Expired
        );
        assert_eq!(stack.undo_last_pop(45_000), UndoOutcome::NothingToUndo);
    }

    #[test]
    fn expired_otp_auto_skip_and_concealed_password_guards() {
        let mut stack = PasteStackState::new();

        // Concealed passwords are rejected without arming the stack.
        assert_eq!(
            stack.enqueue(concealed_entry(100), 1_000),
            EnqueueOutcome::RejectedConcealed
        );
        assert!(!stack.is_armed());
        assert!(stack.is_empty());

        // Already-expired OTPs are rejected at enqueue time without arming.
        assert_eq!(
            stack.enqueue(otp_entry(101, "482 910", 1_000), 1_000),
            EnqueueOutcome::RejectedExpiredOtp
        );
        assert!(!stack.is_armed());

        // Live capture ignores when disarmed, appends when armed, and rejects concealed/expired.
        assert_eq!(
            stack.enqueue_from_live_capture(text_entry(102, "Ignored"), 1_100),
            EnqueueOutcome::IgnoredNotArmed
        );
        stack.arm(1_200);
        assert_eq!(
            stack.enqueue_from_live_capture(concealed_entry(103), 1_250),
            EnqueueOutcome::RejectedConcealed
        );
        assert_eq!(
            stack.enqueue_from_live_capture(otp_entry(104, "111 222", 1_200), 1_250),
            EnqueueOutcome::RejectedExpiredOtp
        );

        // Queue [OTP1 (exp 5_000), OTP2 (exp 6_000), Valid Text].
        assert_eq!(
            stack.enqueue_from_live_capture(otp_entry(105, "482 910", 5_000), 2_000),
            EnqueueOutcome::Enqueued {
                position: 1,
                queue_len: 1
            }
        );
        assert_eq!(
            stack.enqueue_from_live_capture(otp_entry(106, "777 888", 6_000), 2_100),
            EnqueueOutcome::Enqueued {
                position: 2,
                queue_len: 2
            }
        );
        let valid = text_entry(107, "invoice@acme.com");
        assert_eq!(
            stack.enqueue_from_live_capture(valid.clone(), 2_200),
            EnqueueOutcome::Enqueued {
                position: 3,
                queue_len: 3
            }
        );

        // At t=6_500 both OTPs have expired -> auto-skipped (count=2), pops `valid`, auto-disarms.
        assert_eq!(
            stack.pop_next(6_500),
            PopOutcome::Popped {
                entry: valid,
                remaining: 0,
                skipped_expired_otps: 2,
                auto_disarmed: true,
            }
        );
        assert!(!stack.is_armed());

        // If all queued items are expired OTPs, pop_next returns Empty with skipped count and disarms.
        stack.enqueue(otp_entry(108, "999 000", 8_000), 7_000);
        assert_eq!(
            stack.pop_next(8_500),
            PopOutcome::Empty {
                skipped_expired_otps: 1,
                auto_disarmed: true,
            }
        );
        assert!(!stack.is_armed());

        // An OTP popped while valid cannot be undone after it expires (even inside 10s).
        stack.enqueue(otp_entry(109, "314 159", 12_000), 9_000);
        let _ = stack.pop_next(10_000);
        assert_eq!(stack.undo_last_pop(12_500), UndoOutcome::Expired);
    }

    #[test]
    fn load_batch_toggle_dequeue_and_clear() {
        let mut stack = PasteStackState::new();
        let a = text_entry(201, "Field 1");
        let b = text_entry(202, "Field 2");

        let outcome = stack.load_batch(
            vec![
                a.clone(),
                concealed_entry(203),
                otp_entry(204, "000 000", 500),
                a.clone(),
                b.clone(),
            ],
            1_000,
        );
        assert_eq!(
            outcome,
            BatchLoadOutcome {
                loaded: 2,
                rejected_concealed: 1,
                rejected_expired_otps: 1,
                skipped_duplicates: 1,
                armed: true,
            }
        );
        assert_eq!(stack.len(), 2);

        // Toggle removes existing item and re-enqueues it when toggled again.
        assert_eq!(
            stack.toggle_item(a.clone(), 1_100),
            ToggleItemOutcome::Dequeued { queue_len: 1 }
        );
        assert_eq!(
            stack.toggle_item(a.clone(), 1_200),
            ToggleItemOutcome::Enqueued {
                position: 2,
                queue_len: 2
            }
        );
        assert_eq!(
            stack.toggle_item(concealed_entry(205), 1_300),
            ToggleItemOutcome::RejectedConcealed
        );

        assert!(stack.dequeue(b.item_id));
        assert!(!stack.dequeue(b.item_id));
        assert_eq!(stack.len(), 1);

        // Loading an all-invalid batch leaves the stack cleanly disarmed.
        let empty_batch = stack.load_batch(vec![concealed_entry(206)], 2_000);
        assert_eq!(empty_batch.loaded, 0);
        assert!(!empty_batch.armed);
        assert!(!stack.is_armed());

        // Toggle armed + clear.
        assert!(stack.toggle_armed(2_100));
        assert!(!stack.toggle_armed(2_200));
        stack.enqueue(a, 2_300);
        stack.clear();
        assert!(!stack.is_armed());
        assert!(stack.is_empty());
        assert_eq!(stack.undo_last_pop(2_400), UndoOutcome::NothingToUndo);
    }

    #[test]
    fn experimental_auto_pop_30s_idle_disarm_and_bypass_guards() {
        let mut stack = PasteStackState::new();

        // Off by default and cannot be enabled while disarmed.
        assert!(!stack.is_auto_pop_experimental());
        assert!(!stack.set_auto_pop_experimental(true, 1_000));
        assert!(stack.should_bypass_auto_pop(false, false));

        // Enqueue 2 items and enable experimental Auto-Pop at t=1_000.
        stack.enqueue(text_entry(301, "User"), 1_000);
        stack.enqueue(text_entry(302, "Org"), 1_000);
        assert!(stack.set_auto_pop_experimental(true, 1_000));
        assert!(stack.is_auto_pop_experimental());
        assert!(stack.is_auto_pop_active());

        // Security bypass checks: password manager and elevated admin ALWAYS bypass.
        assert!(!stack.should_bypass_auto_pop(false, false));
        assert!(stack.should_bypass_auto_pop(true, false));
        assert!(stack.should_bypass_auto_pop(false, true));
        assert!(stack.should_bypass_auto_pop(true, true));

        // Still active at 29_999ms idle.
        assert!(!stack.check_auto_pop_idle_timeout(1_000 + AUTO_POP_IDLE_DISARM_MS - 1));
        assert!(stack.is_auto_pop_experimental());

        // Popping resets the 30s inactivity timer.
        let _ = stack.pop_next(25_000);
        assert!(!stack.check_auto_pop_idle_timeout(25_000 + AUTO_POP_IDLE_DISARM_MS - 1));
        assert!(stack.is_auto_pop_experimental());

        // At 30_000ms after last activity -> disarms both Auto-Pop and armed state!
        assert!(stack.check_auto_pop_idle_timeout(25_000 + AUTO_POP_IDLE_DISARM_MS));
        assert!(!stack.is_auto_pop_experimental());
        assert!(!stack.is_armed());
        assert!(stack.should_bypass_auto_pop(false, false));

        // Calling again after disarm returns false (idempotent).
        assert!(!stack.check_auto_pop_idle_timeout(100_000));

        // Emptying via pop_next immediately disarms Auto-Pop as well.
        stack.arm(101_000);
        assert!(stack.set_auto_pop_experimental(true, 101_000));
        let _ = stack.pop_next(102_000); // pops remaining "Org"
        assert!(!stack.is_auto_pop_experimental());
        assert!(!stack.is_armed());
    }

    #[test]
    fn snapshot_dto_uses_string_uuids_and_round_trips_json() {
        let mut stack = PasteStackState::new();
        let v7_id = Uuid::now_v7();
        let first = PasteStackEntry {
            item_id: v7_id,
            preview_label: "First".to_string(),
            is_otp: false,
            expires_at_ms: None,
            is_concealed: false,
        };
        let second = text_entry(402, "Second");
        let third = text_entry(403, "Third");

        stack.enqueue(first.clone(), 1_000);
        stack.enqueue(second.clone(), 1_100);
        stack.enqueue(third.clone(), 1_200);
        stack.set_auto_pop_experimental(true, 1_200);
        let _ = stack.pop_next(2_000); // pops First

        let snap = stack.snapshot(5_000);
        assert!(snap.armed);
        assert_eq!(snap.mode, PasteStackMode::Fifo);
        assert!(snap.auto_pop_experimental);
        assert_eq!(snap.len, 2);
        assert_eq!(snap.items[0].item_id, second.item_id.to_string());
        assert_eq!(snap.items[0].position, 1);
        assert_eq!(snap.items[1].item_id, third.item_id.to_string());
        assert_eq!(snap.items[1].position, 2);
        assert_eq!(snap.next_item_id, Some(second.item_id.to_string()));
        assert_eq!(snap.next_preview_label.as_deref(), Some("Second"));
        assert!(snap.can_undo);
        assert_eq!(snap.undo_remaining_ms, Some(7_000));
        assert_eq!(snap.last_popped_item_id, Some(v7_id.to_string()));
        assert_eq!(snap.auto_pop_idle_remaining_ms, Some(27_000));

        let json = serde_json::to_string(&snap).expect("serialize snapshot");
        assert!(json.contains(&v7_id.to_string()));
        assert!(json.contains("\"fifo\""));
        let decoded: PasteStackSnapshot =
            serde_json::from_str(&json).expect("deserialize snapshot");
        assert_eq!(decoded, snap);

        // After undo window expires, snapshot reports can_undo = false.
        let snap_later = stack.snapshot(12_500);
        assert!(!snap_later.can_undo);
        assert_eq!(snap_later.undo_remaining_ms, None);
        assert_eq!(snap_later.last_popped_item_id, None);

        // LIFO snapshot orders items in pop order (Third=#1, Second=#2).
        stack.set_mode(PasteStackMode::Lifo);
        let snap_lifo = stack.snapshot(5_000);
        assert_eq!(snap_lifo.mode, PasteStackMode::Lifo);
        assert_eq!(snap_lifo.items[0].item_id, third.item_id.to_string());
        assert_eq!(snap_lifo.items[0].position, 1);
        assert_eq!(snap_lifo.items[1].item_id, second.item_id.to_string());
        assert_eq!(snap_lifo.items[1].position, 2);
        assert_eq!(snap_lifo.next_item_id, Some(third.item_id.to_string()));

        // PasteStackEntry & outcome DTOs round-trip JSON cleanly without uuid/serde feature.
        let entry_json = serde_json::to_string(&first).expect("serialize entry");
        assert!(entry_json.contains(&v7_id.to_string()));
        let entry_decoded: PasteStackEntry =
            serde_json::from_str(&entry_json).expect("deserialize entry");
        assert_eq!(entry_decoded, first);

        let pop_outcome = PopOutcome::Popped {
            entry: first,
            remaining: 2,
            skipped_expired_otps: 1,
            auto_disarmed: false,
        };
        let pop_json = serde_json::to_string(&pop_outcome).expect("serialize pop outcome");
        let pop_decoded: PopOutcome =
            serde_json::from_str(&pop_json).expect("deserialize pop outcome");
        assert_eq!(pop_decoded, pop_outcome);
    }

    #[test]
    fn drain_valid_empty_pop_and_undo_dedup_edge_cases() {
        let mut stack = PasteStackState::new();

        // Popping an already-disarmed empty stack reports auto_disarmed = false.
        assert_eq!(
            stack.pop_next(1_000),
            PopOutcome::Empty {
                skipped_expired_otps: 0,
                auto_disarmed: false,
            }
        );

        // Popping an armed empty stack auto-disarms cleanly.
        stack.arm(1_100);
        assert_eq!(
            stack.pop_next(1_200),
            PopOutcome::Empty {
                skipped_expired_otps: 0,
                auto_disarmed: true,
            }
        );
        assert!(!stack.is_armed());

        // Emptying queue via dequeue immediately releases experimental Auto-Pop.
        let only = text_entry(501, "Only");
        stack.enqueue(only.clone(), 2_000);
        assert!(stack.set_auto_pop_experimental(true, 2_000));
        assert!(stack.dequeue(only.item_id));
        assert!(!stack.is_auto_pop_experimental());

        // Enqueue in LIFO mode reports position 1 for newly pushed item.
        stack.set_mode(PasteStackMode::Lifo);
        let a = text_entry(502, "A");
        let b = text_entry(503, "B");
        assert_eq!(
            stack.enqueue(a.clone(), 3_000),
            EnqueueOutcome::Enqueued {
                position: 1,
                queue_len: 1
            }
        );
        assert_eq!(
            stack.enqueue(b.clone(), 3_100),
            EnqueueOutcome::Enqueued {
                position: 1,
                queue_len: 2
            }
        );

        // Undo deduplicates cleanly if the popped item was manually re-enqueued beforehand.
        let _ = stack.pop_next(3_200); // pops B
        stack.enqueue(b.clone(), 3_300); // re-enqueue B manually
        let _ = stack.undo_last_pop(3_400);
        assert_eq!(stack.len(), 2);
        assert_eq!(stack.peek_next(), Some(&b));

        // drain_valid skips expired OTPs, preserves active order, and disarms cleanly.
        stack.clear();
        stack.set_mode(PasteStackMode::Fifo);
        stack.enqueue(a.clone(), 4_000);
        stack.enqueue(otp_entry(504, "123 456", 4_500), 4_100);
        stack.enqueue(b.clone(), 4_200);
        let (valid, skipped) = stack.drain_valid(5_000);
        assert_eq!(valid, vec![a, b]);
        assert_eq!(skipped, 1);
        assert!(!stack.is_armed());
        assert!(stack.is_empty());
    }

    #[test]
    fn state_dto_matches_frontend_contract_and_preserves_enqueue_order() {
        let mut stack = PasteStackState::new();
        let a = text_entry(601, "Alpha");
        let b = text_entry(602, "https://example.com");

        stack.enqueue_with_meta(
            a.clone(),
            PasteStackItemMeta {
                primary_type: "Text".into(),
                origin_device_name: "MacBook Pro".into(),
                enqueued_at_ms: 1_000,
            },
            1_000,
        );
        stack.enqueue_with_meta(
            b.clone(),
            PasteStackItemMeta {
                primary_type: "Url".into(),
                origin_device_name: "PrabeshPC".into(),
                enqueued_at_ms: 1_500,
            },
            1_500,
        );

        // Even when mode is LIFO, PasteStackStateDto.items preserves enqueue order [Alpha, Url]
        // so the frontend reads items[items.length - 1] for LIFO next item cleanly.
        stack.set_mode(PasteStackMode::Lifo);
        let dto = stack.to_state_dto(2_000);
        assert!(dto.armed);
        assert_eq!(dto.mode, PasteStackMode::Lifo);
        assert_eq!(dto.items.len(), 2);
        assert_eq!(dto.items[0].preview_text, "Alpha");
        assert_eq!(dto.items[0].origin_device_name, "MacBook Pro");
        assert_eq!(dto.items[1].preview_text, "https://example.com");
        assert_eq!(dto.items[1].primary_type, "Url");
        assert!(!dto.can_undo_last_pop);
        assert!(dto.last_popped_item.is_none());

        // Pop in LIFO pops "https://example.com" and populates undo fields for 10s.
        let (outcome, pop_res) = stack.pop_next_dto(3_000);
        assert!(matches!(outcome, PopOutcome::Popped { remaining: 1, .. }));
        let popped = pop_res.popped.expect("popped item");
        assert_eq!(popped.preview_text, "https://example.com");
        assert_eq!(popped.primary_type, "Url");
        assert!(pop_res.state.can_undo_last_pop);
        assert_eq!(pop_res.state.last_popped_at_ms, Some(3_000));
        assert_eq!(
            pop_res
                .state
                .last_popped_item
                .as_ref()
                .map(|i| i.item_id.as_str()),
            Some(b.item_id.to_string().as_str())
        );

        let json = serde_json::to_string(&pop_res.state).expect("serialize PasteStackStateDto");
        assert!(json.contains("\"can_undo_last_pop\":true"));
        assert!(json.contains("\"last_popped_item\""));
        assert!(json.contains("\"last_popped_at_ms\":3000"));
        assert!(json.contains("\"preview_text\":\"Alpha\""));

        // After undo window expires, can_undo_last_pop becomes false.
        let expired = stack.to_state_dto(3_000 + UNDO_WINDOW_MS + 1);
        assert!(!expired.can_undo_last_pop);
        assert!(expired.last_popped_item.is_none());
        assert!(expired.last_popped_at_ms.is_none());
    }
}
