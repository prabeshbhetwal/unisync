//! Anti-lag desktop event pump, state reconciliation helpers, tray attention badges,
//! and close-to-tray / window-lifecycle policy helpers.
//!
//! Guarantees that under heavy file transfers, clipboard bursts, or `broadcast::RecvError::Lagged`,
//! ZERO incoming OTPs, pending Team offers, active file transfers, Spaces changes, Ambient HUD
//! updates, tray status/tooltip updates, or `unisync://changed` notifications are ever dropped.

use crate::overlay_windows::{
    AMBIENT_HUD_LABEL, MAIN_WINDOW_LABEL, QUICK_OVERLAY_LABEL, QUICK_OVERLAY_LABELS,
    SHELF_POPOVER_LABEL, WORK_OVERLAY_LABEL,
};
use crate::peer_name_for_engine;
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use tracing::warn;
use unisync_core::{
    EngineEvent, OtpConfig, SpacesState, TeamArrivalOfferSnapshot, TeamDispatchBatchReceipt,
    TransferSnapshot, TransferStatus, UniSyncEngine,
};
use unisync_protocol::{PasteMutation, PasteRecord};
use uuid::Uuid;

/// Auxiliary overlay labels that may be visible while `main` is closed/minimized to tray.
pub(crate) const AUXILIARY_WINDOW_LABELS: [&str; 4] = [
    QUICK_OVERLAY_LABEL,
    WORK_OVERLAY_LABEL,
    AMBIENT_HUD_LABEL,
    SHELF_POPOVER_LABEL,
];

/// Returns `true` when `status` represents an in-flight or awaiting-decision file transfer.
pub(crate) fn is_active_transfer_status(status: TransferStatus) -> bool {
    matches!(status, TransferStatus::Offered | TransferStatus::Transferring)
}

// -----------------------------------------------------------------------------
// Close-to-Tray & Window Lifecycle Invariants (Cross-Platform Pure Helpers)
// -----------------------------------------------------------------------------

/// Returns `true` if a `WindowEvent::CloseRequested` on `window_label` must be intercepted
/// (`api.prevent_close()` + `window.hide()`) so the desktop engine keeps running continuously
/// in the tray/menu bar.
///
/// Only explicit shutdown (`shutting_down == true`) permits persistent windows (`main` and
/// pre-warmed `quick-overlay`) to close and terminate.
pub(crate) fn should_prevent_window_close(window_label: &str, shutting_down: bool) -> bool {
    !shutting_down
        && (window_label == MAIN_WINDOW_LABEL || QUICK_OVERLAY_LABELS.contains(&window_label))
}

/// Returns `true` if a `RunEvent::ExitRequested` must be prevented (`api.prevent_exit()`).
///
/// Tauri 2 emits `RunEvent::ExitRequested { code: None, .. }` whenever the last window is
/// destroyed (for example if an ephemeral overlay is auto-GC'd while no visible window remains).
/// Explicit quit paths (`app.exit(0)` / SIGTERM / updater exit) pass `code: Some(_)` and set
/// `shutting_down = true`, allowing clean shutdown.
pub(crate) fn should_prevent_exit_request(code: Option<i32>, shutting_down: bool) -> bool {
    !shutting_down && code.is_none()
}

/// Returns `true` when a macOS Dock/app `RunEvent::Reopen` should show and focus `main`.
///
/// Crucially, `has_visible_windows` can be `true` while `main` is hidden if the non-activating
/// `ambient-hud` (OTP pill or Team Arrival Blade) is visible on screen; clicking the Dock icon
/// must still restore `main` whenever `main` is hidden or minimized.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub(crate) fn should_show_main_on_macos_reopen(
    has_visible_windows: bool,
    main_visible: bool,
    main_minimized: bool,
) -> bool {
    !has_visible_windows || !main_visible || main_minimized
}

/// Returns `true` if gaining focus on `window_label` should consume `AppState::pending_ui_refresh`.
///
/// Only `main` owns `pending_ui_refresh`; focusing `quick-overlay` or another auxiliary window
/// must never consume and discard `main`'s deferred refresh flag.
pub(crate) fn should_consume_pending_ui_refresh_on_focus(window_label: &str) -> bool {
    window_label == MAIN_WINDOW_LABEL
}

/// Emission plan for debounced `unisync://changed` notifications.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChangedEmissionPlan {
    /// `main` is active: clear `pending_ui_refresh` and broadcast globally to all windows.
    EmitGlobal,
    /// `main` is hidden/minimized: keep `pending_ui_refresh = true` for `main` while still
    /// delivering live `unisync://changed` to any currently visible auxiliary overlay windows.
    DeferMainAndEmitVisibleOverlays(Vec<&'static str>),
}

/// Decides how a debounced `unisync://changed` event should be delivered when `main` may be
/// hidden or minimized to the system tray.
pub(crate) fn changed_emission_plan(
    main_inactive: bool,
    visible_auxiliary_labels: &[&'static str],
) -> ChangedEmissionPlan {
    if !main_inactive {
        ChangedEmissionPlan::EmitGlobal
    } else {
        ChangedEmissionPlan::DeferMainAndEmitVisibleOverlays(visible_auxiliary_labels.to_vec())
    }
}

const DISPATCH_QUEUED: u8 = 0b01;
const DISPATCH_IMMEDIATE: u8 = 0b10;

/// Lock-free single-word coalescer scheduling `unisync://changed` visibility checks and emissions
/// onto the OS main thread asynchronously (at most one queued closure at a time).
///
/// Prevents `run_engine_event_pump` from ever blocking on synchronous `is_visible()` /
/// `is_minimized()` main-thread roundtrips when a modal file dialog, menu tracking, or window
/// resize drag loop holds the GUI thread.
#[derive(Debug, Default)]
pub(crate) struct ChangedDispatchCoalescer {
    bits: AtomicU8,
}

impl ChangedDispatchCoalescer {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Records a `unisync://changed` dispatch request and returns `true` iff the caller must
    /// enqueue a fresh main-thread closure (`DISPATCH_QUEUED` transitioned `0 -> 1`).
    pub(crate) fn request(&self, immediate: bool) -> bool {
        let mask = if immediate {
            DISPATCH_QUEUED | DISPATCH_IMMEDIATE
        } else {
            DISPATCH_QUEUED
        };
        let prev = self.bits.fetch_or(mask, Ordering::AcqRel);
        (prev & DISPATCH_QUEUED) == 0
    }

    /// Atomically consumes both flags at the start of the main-thread closure and returns `true`
    /// if an immediate full broadcast was requested.
    pub(crate) fn take_on_main_thread(&self) -> bool {
        let prev = self.bits.swap(0, Ordering::AcqRel);
        (prev & DISPATCH_IMMEDIATE) != 0
    }

    /// Clears only `DISPATCH_QUEUED` when scheduling onto the main thread fails so a subsequent
    /// attempt can retry without losing a pending immediate escalation.
    pub(crate) fn clear_queued_on_dispatch_error(&self) {
        self.bits.fetch_and(!DISPATCH_QUEUED, Ordering::AcqRel);
    }
}

// -----------------------------------------------------------------------------
// Tray Attention Snapshot & Tooltip / Badge Formatting
// -----------------------------------------------------------------------------

/// Point-in-time summary of active background arrivals that should be reflected in the
/// system tray / menu bar status label, hover tooltip, and macOS menu-bar badge.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TrayAttentionSnapshot {
    pub incoming_pairing_from: Option<String>,
    pub active_otp_count: usize,
    pub pending_team_offers: usize,
    pub pending_team_joins: usize,
    pub active_transfers: usize,
}

impl TrayAttentionSnapshot {
    /// Collects live attention counts directly from `engine`.
    /// Intended to be called on a blocking worker thread (never on the UI or async runtime thread).
    pub(crate) fn collect(engine: &UniSyncEngine) -> Self {
        let active_otp_count = if engine.otp_config().enabled {
            engine
                .list_active_otps()
                .map(|v| v.into_iter().filter(is_unconsumed_active_otp).count())
                .unwrap_or(0)
        } else {
            0
        };
        let pending_team_offers = engine.list_pending_team_offers().len();
        let active_transfers = engine
            .list_transfers()
            .into_iter()
            .filter(|t| is_active_transfer_status(t.status))
            .count();
        Self::from_parts(engine, active_otp_count, pending_team_offers, active_transfers)
    }

    /// Builds a [`TrayAttentionSnapshot`] reusing already-queried OTP, team offer, and transfer
    /// counts to avoid redundant SQLite or store reads during lag reconciliation.
    pub(crate) fn from_parts(
        engine: &UniSyncEngine,
        active_otp_count: usize,
        pending_team_offers: usize,
        active_transfers: usize,
    ) -> Self {
        let incoming_pairing_from = engine
            .nearby_pairing_prompt()
            .filter(|p| p.incoming)
            .map(|p| p.device_name);
        let pending_team_joins = engine
            .pending_team_nearby_joins()
            .into_iter()
            .filter(|r| r.incoming)
            .count();
        Self {
            incoming_pairing_from,
            active_otp_count,
            pending_team_offers,
            pending_team_joins,
            active_transfers,
        }
    }

    /// Total count of active incoming arrivals / pending requests needing attention.
    pub(crate) fn attention_badge_count(&self) -> usize {
        usize::from(self.incoming_pairing_from.is_some())
            + self.active_otp_count
            + self.pending_team_offers
            + self.pending_team_joins
            + self.active_transfers
    }
}

/// Enhances the base tray `(status_label, tooltip)` with active arrival/pairing attention info.
///
/// When `attention` has zero pending items, returns `(base_label, base_tooltip)` completely
/// unchanged.
pub(crate) fn format_tray_with_attention(
    base_label: String,
    base_tooltip: String,
    attention: &TrayAttentionSnapshot,
) -> (String, String) {
    let mut parts: Vec<String> = Vec::with_capacity(4);
    if attention.active_otp_count > 0 {
        parts.push(if attention.active_otp_count == 1 {
            "1 code".to_string()
        } else {
            format!("{} codes", attention.active_otp_count)
        });
    }
    if attention.pending_team_offers > 0 {
        parts.push(if attention.pending_team_offers == 1 {
            "1 team offer".to_string()
        } else {
            format!("{} team offers", attention.pending_team_offers)
        });
    }
    if attention.pending_team_joins > 0 {
        parts.push(if attention.pending_team_joins == 1 {
            "1 join request".to_string()
        } else {
            format!("{} join requests", attention.pending_team_joins)
        });
    }
    if attention.active_transfers > 0 {
        parts.push(if attention.active_transfers == 1 {
            "1 transfer".to_string()
        } else {
            format!("{} transfers", attention.active_transfers)
        });
    }

    let suffix = if parts.is_empty() {
        None
    } else {
        Some(parts.join(" · "))
    };

    if let Some(ref peer_name) = attention.incoming_pairing_from {
        let label = match &suffix {
            Some(extra) => format!("Pairing request from {peer_name} · {extra}"),
            None => format!("Pairing request from {peer_name}"),
        };
        let tooltip = match &suffix {
            Some(extra) => format!("UniSync — Pairing request from {peer_name} · {extra}"),
            None => format!("UniSync — Pairing request from {peer_name}"),
        };
        return (label, tooltip);
    }

    match suffix {
        Some(extra) => (
            format!("{base_label} · {extra}"),
            format!("{base_tooltip} · {extra}"),
        ),
        None => (base_label, base_tooltip),
    }
}

/// Compact menu-bar badge title for macOS (`NSStatusItem.title`) showing active arrival counts
/// when non-zero, and clearing to `None` when idle.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub(crate) fn macos_tray_badge_title(attention: &TrayAttentionSnapshot) -> Option<String> {
    let count = attention.attention_badge_count();
    if count == 0 {
        None
    } else {
        Some(format!(" {count}"))
    }
}

// -----------------------------------------------------------------------------
// Anti-Lag Snapshot & Reconciliation State Machine
// -----------------------------------------------------------------------------

/// Live engine snapshot collected during `RecvError::Lagged(skipped)` recovery.
#[derive(Debug, Clone)]
pub(crate) struct LiveReconciliationSnapshot {
    pub otp_config: OtpConfig,
    pub local_device_id: unisync_protocol::DeviceId,
    /// `(record, resolved_origin_device_name)` for every currently active unexpired OTP.
    pub active_otps: Vec<(PasteRecord, String)>,
    /// Previously seen or clipboard-tracked IDs confirmed inactive by an individual lookup.
    pub inactive_otp_ids: Vec<Uuid>,
    /// Active OTP item IDs already dismissed from the Ambient HUD popup in this session.
    pub hud_dismissed_otp_ids: HashSet<Uuid>,
    pub pending_team_offers: Vec<TeamArrivalOfferSnapshot>,
    pub transfers: Vec<TransferSnapshot>,
    pub spaces_state: SpacesState,
    pub tray_attention: TrayAttentionSnapshot,
}

/// Walk active rows newest first. Callers apply their own eligibility rules
/// before deciding whether they have enough records to stop paging.
pub(crate) fn scan_active_otp_pages(
    engine: &UniSyncEngine,
    mut visit: impl FnMut(PasteRecord) -> bool,
) {
    let filter = unisync_core::ShelfSearchFilter::default()
        .with_sort_order(unisync_core::storage::SortOrder::ChronologicalOnly)
        .with_active_otp_only(true)
        .with_limit(100);
    let mut cursor = None;
    loop {
        let Ok(page) = engine
            .storage()
            .search_items_page(&filter, cursor.as_ref(), false)
        else {
            warn!("active OTP page unavailable");
            break;
        };
        for record in page.items {
            if record.otp_info.is_some() && !visit(record) {
                return;
            }
        }
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
}

impl LiveReconciliationSnapshot {
    /// Captures all live state from `engine` required to recover cleanly from a lagged event
    /// broadcast without missing any OTP, Team offer, file transfer, Spaces, Ambient HUD, or
    /// tray state transition.
    pub(crate) fn capture(
        engine: &UniSyncEngine,
        known_otp_ids: HashSet<Uuid>,
        hud_dismissed_otp_ids: HashSet<Uuid>,
    ) -> Self {
        let otp_config = engine.otp_config();
        // The HUD's first 100 rows can all be local or consumed. Scan the
        // active index by cursor, then let reconciliation order all candidates.
        let storage = engine.storage();
        let mut active_otps = Vec::new();
        let mut active_ids = HashSet::new();
        scan_active_otp_pages(engine, |record| {
            if active_ids.insert(record.id) {
                let origin = peer_name_for_engine(engine, record.origin_device_id);
                active_otps.push((record, origin));
            }
            true
        });
        // Even an interrupted scan cannot authorize clearing an unseen row.
        let inactive_otp_ids = confirmed_inactive_otps(known_otp_ids, &active_ids, |id| {
            let Some(record) = storage.get_item(id).ok()? else {
                return Some(false);
            };
            Some(record.otp_info.is_some() && storage.is_clipboard_item_visible(id).ok()?)
        });
        let pending_team_offers = engine.list_pending_team_offers();
        let transfers = engine.list_transfers();
        let spaces_state = engine.get_spaces_state();
        let active_transfers = transfers
            .iter()
            .filter(|t| is_active_transfer_status(t.status))
            .count();
        let active_otp_count = if otp_config.enabled {
            active_otps
                .iter()
                .filter(|(rec, _)| is_unconsumed_active_otp(rec))
                .count()
        } else {
            0
        };
        let tray_attention = TrayAttentionSnapshot::from_parts(
            engine,
            active_otp_count,
            pending_team_offers.len(),
            active_transfers,
        );
        Self {
            otp_config,
            local_device_id: engine.device_id(),
            active_otps,
            inactive_otp_ids,
            hud_dismissed_otp_ids,
            pending_team_offers,
            transfers,
            spaces_state,
            tray_attention,
        }
    }
}

fn confirmed_inactive_otps(
    known: HashSet<Uuid>,
    page: &HashSet<Uuid>,
    mut is_active: impl FnMut(Uuid) -> Option<bool>,
) -> Vec<Uuid> {
    known
        .difference(page)
        .copied()
        .filter(|&id| is_active(id) == Some(false))
        .collect()
}

/// Deterministic reconciliation actions produced by [`EventPumpTracker::reconcile_from_snapshot`].
#[derive(Debug, Clone)]
pub(crate) struct LagReconciliationPlan {
    pub skipped: u64,
    pub otp_enabled: bool,
    pub newly_arrived_otps: Vec<(PasteRecord, String)>,
    /// The sole OTP ID permitted to auto-copy during this lag replay, selected from the newest
    /// eligible live OTP BEFORE filtering already-delivered IDs so an older unseen OTP can never
    /// overwrite a newer live OTP that was already delivered.
    pub auto_copy_otp_id: Option<Uuid>,
    pub expired_otp_ids: Vec<Uuid>,
    pub newly_arrived_team_offers: Vec<TeamArrivalOfferSnapshot>,
    pub transfers_to_emit: Vec<TransferSnapshot>,
    pub spaces_state: SpacesState,
    #[allow(dead_code)]
    pub tray_attention: TrayAttentionSnapshot,
    pub sync_ambient_hud: bool,
    pub refresh_tray: bool,
    pub emit_teams_changed: bool,
    pub emit_changed: bool,
    pub emit_presence_lag: bool,
}

/// Decision returned by [`EventPumpTracker::note_transfer_updated`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TransferUpdateDecision {
    pub emit_transfer: bool,
    pub refresh_tray: bool,
}

/// Maximum number of recently delivered OTP / Team offer IDs retained for lag-vs-live
/// deduplication so buffered ring-buffer events never double-deliver after lag recovery.
/// Sized above the engine broadcast channel capacity (2048) with 2x headroom while remaining
/// strictly bounded in memory across unbounded uptime without lag.
const MAX_DELIVERED_DEDUP_IDS: usize = 4096;

/// Bounded FIFO-evicting UUID set for deduplicating OTP and Team offer deliveries across
/// `RecvError::Lagged` snapshot reconciliation and normal buffered `Ok(EngineEvent::...)` reads.
#[derive(Debug, Default)]
struct BoundedIdSet {
    ids: HashSet<Uuid>,
    order: VecDeque<Uuid>,
}

impl BoundedIdSet {
    fn insert(&mut self, id: Uuid) -> bool {
        if !self.ids.insert(id) {
            return false;
        }
        self.order.push_back(id);
        while self.order.len() > MAX_DELIVERED_DEDUP_IDS {
            if let Some(oldest) = self.order.pop_front() {
                self.ids.remove(&oldest);
            }
        }
        true
    }

    fn contains(&self, id: &Uuid) -> bool {
        self.ids.contains(id)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.ids.len()
    }
}

/// Returns `true` when `rec` is an active, non-deleted, unconsumed OTP record.
pub(crate) fn is_unconsumed_active_otp(rec: &PasteRecord) -> bool {
    !rec.is_deleted
        && rec
            .otp_info
            .as_ref()
            .is_some_and(|otp| otp.consumed_at_ms.is_none())
}

type OtpRecencyKey = (u64, u32, u64, u32);

/// Chronological sort key (oldest -> newest) for replaying lagged OTPs without reversing recency.
fn otp_recency_key(rec: &PasteRecord) -> OtpRecencyKey {
    (
        rec.updated_hlc.physical_ms,
        rec.updated_hlc.logical,
        rec.created_hlc.physical_ms,
        rec.created_hlc.logical,
    )
}

/// Tracks seen OTPs, pending Team offers, and transfer progress across normal events and
/// `RecvError::Lagged(skipped)` bursts so lag recovery surfaces every missed arrival exactly
/// once while pruning/clearing anything that expired or finished during the lag window.
#[derive(Debug, Default)]
pub(crate) struct EventPumpTracker {
    seen_active_otp_ids: HashSet<Uuid>,
    live_delivered_otp_keys: HashMap<Uuid, OtpRecencyKey>,
    delivered_otp_ids: BoundedIdSet,
    delivered_team_offer_ids: BoundedIdSet,
    // A snapshot can be larger than the broadcast ring. Keep only IDs from the
    // latest pending set, separate from the bounded recent live-event history.
    delivered_pending_team_ids: HashSet<Uuid>,
    live_team_arrivals_since_snapshot: usize,
    seen_transfer_states: HashMap<Uuid, (TransferStatus, u64, u32)>,
    transfer_last_emit: HashMap<Uuid, Instant>,
}

impl EventPumpTracker {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub(crate) fn delivered_otp_dedup_len(&self) -> usize {
        self.delivered_otp_ids.len()
    }

    #[cfg(test)]
    pub(crate) fn delivered_team_offer_dedup_len(&self) -> usize {
        self.delivered_team_offer_ids.len()
    }

    /// Records an incoming `EngineEvent::OtpReceived` and returns `Some(allow_auto_copy)` iff
    /// this OTP has NOT already been delivered (e.g. by lag recovery before a still-buffered
    /// broadcast event). `allow_auto_copy` is `false` whenever a strictly newer live OTP has
    /// already been delivered so an out-of-order older code never overwrites a newer code.
    pub(crate) fn note_otp_received(&mut self, record: &PasteRecord) -> Option<bool> {
        if self.live_delivered_otp_keys.contains_key(&record.id)
            || !self.delivered_otp_ids.insert(record.id)
        {
            return None;
        }
        let key = otp_recency_key(record);
        let has_newer_delivered_live = self
            .live_delivered_otp_keys
            .values()
            .any(|&live_key| live_key > key);
        self.seen_active_otp_ids.insert(record.id);
        self.live_delivered_otp_keys.insert(record.id, key);
        Some(!has_newer_delivered_live)
    }

    /// Records a locally captured OTP (`EngineEvent::LocalPasteCaptured`) as active and surfaced
    /// so later lag recovery does not falsely re-announce or auto-copy it, while still detecting
    /// if it subsequently expires during a lag window.
    pub(crate) fn note_local_otp_captured(&mut self, item_id: Uuid) {
        self.seen_active_otp_ids.insert(item_id);
        self.delivered_otp_ids.insert(item_id);
    }

    pub(crate) fn note_otp_consumed(&mut self, item_id: Uuid) {
        self.live_delivered_otp_keys.remove(&item_id);
    }

    pub(crate) fn note_otp_ended(&mut self, item_id: Uuid) {
        self.seen_active_otp_ids.remove(&item_id);
        self.live_delivered_otp_keys.remove(&item_id);
    }

    /// Records an incoming `EngineEvent::TeamOfferArrived` and returns `true` iff this dispatch
    /// has NOT already been delivered (e.g. by lag recovery before a still-buffered event).
    pub(crate) fn note_team_offer_arrived(&mut self, dispatch_id: Uuid) -> bool {
        if self.delivered_pending_team_ids.contains(&dispatch_id)
            || !self.delivered_team_offer_ids.insert(dispatch_id)
        {
            return false;
        }
        self.live_team_arrivals_since_snapshot += 1;
        true
    }

    /// Before live deliveries can roll out of the FIFO, keep just those IDs
    /// that are still pending. New offers may already be in storage while
    /// their broadcasts are queued, so intersect with known deliveries.
    fn checkpoint_team_deliveries(&mut self, pending: &[TeamArrivalOfferSnapshot]) {
        self.delivered_pending_team_ids = pending
            .iter()
            .map(|offer| offer.dispatch_id.0)
            .filter(|id| {
                self.delivered_pending_team_ids.contains(id)
                    || self.delivered_team_offer_ids.contains(id)
            })
            .collect();
        self.live_team_arrivals_since_snapshot = 0;
    }

    pub(crate) fn note_transfer_updated(
        &mut self,
        snap: &TransferSnapshot,
        now: Instant,
        throttle: Duration,
    ) -> TransferUpdateDecision {
        let prev_status = self.seen_transfer_states.get(&snap.transfer_id).map(|s| s.0);
        let status_changed = prev_status != Some(snap.status);
        let was_active = prev_status.is_some_and(is_active_transfer_status);
        let now_active = is_active_transfer_status(snap.status);

        self.seen_transfer_states.insert(
            snap.transfer_id,
            (snap.status, snap.transferred_bytes, snap.completed_files),
        );

        let is_streaming = snap.status == TransferStatus::Transferring;
        let emit_transfer = if is_streaming && !status_changed {
            match self.transfer_last_emit.get(&snap.transfer_id) {
                Some(last) if now.duration_since(*last) < throttle => false,
                _ => {
                    self.transfer_last_emit.insert(snap.transfer_id, now);
                    true
                }
            }
        } else {
            if is_streaming {
                self.transfer_last_emit.insert(snap.transfer_id, now);
            } else {
                self.transfer_last_emit.remove(&snap.transfer_id);
            }
            true
        };

        let refresh_tray = status_changed && (was_active || now_active);
        TransferUpdateDecision {
            emit_transfer,
            refresh_tray,
        }
    }

    /// Reconciles tracker state against a freshly captured [`LiveReconciliationSnapshot`] after
    /// `RecvError::Lagged(skipped)` and returns a complete [`LagReconciliationPlan`].
    pub(crate) fn reconcile_from_snapshot(
        &mut self,
        skipped: u64,
        snapshot: LiveReconciliationSnapshot,
    ) -> LagReconciliationPlan {
        // Clear transfer progress throttle timestamps so post-lag updates emit promptly.
        self.transfer_last_emit.clear();

        // 1. Active OTPs: surface any unseen active unconsumed OTPs oldest-to-newest so replay
        //    never reverses recency or overwrites the clipboard with an older code, and expire/clear
        //    any previously seen or clipboard-tracked OTPs that are no longer active.
        let mut expired_otp_ids = snapshot.inactive_otp_ids;
        expired_otp_ids.sort_unstable();
        for &id in &expired_otp_ids {
            self.note_otp_ended(id);
        }
        for (rec, _) in &snapshot.active_otps {
            if !is_unconsumed_active_otp(rec) || rec.origin_device_id == snapshot.local_device_id {
                self.live_delivered_otp_keys.remove(&rec.id);
            }
        }
        let max_prior_delivered_live_key = self
            .live_delivered_otp_keys
            .iter()
            .filter(|(id, _)| !snapshot.hud_dismissed_otp_ids.contains(*id))
            .map(|(_, key)| *key)
            .max();

        // Storage returns active OTPs newest-first (`ORDER BY updated_phys_ms DESC, ...`).
        // Reverse first so equal timestamps preserve oldest -> newest order, then stably sort
        // ascending by HLC recency so replay always progresses oldest -> newest.
        let mut sorted_active_otps: Vec<(PasteRecord, String)> =
            snapshot.active_otps.into_iter().rev().collect();
        sorted_active_otps.sort_by_key(|(rec, _)| otp_recency_key(rec));

        // Select the newest eligible live OTP BEFORE filtering already-delivered IDs so an older
        // unseen OTP can NEVER steal `allow_auto_copy = true` and overwrite a newer live OTP that
        // was already delivered.
        let newest_eligible_live = if snapshot.otp_config.enabled {
            sorted_active_otps
                .iter()
                .rev()
                .find(|(rec, _)| {
                    rec.origin_device_id != snapshot.local_device_id
                        && is_unconsumed_active_otp(rec)
                        && !snapshot.hud_dismissed_otp_ids.contains(&rec.id)
                })
                .map(|(rec, _)| (rec.id, otp_recency_key(rec)))
        } else {
            None
        };

        // Exclude already HUD-dismissed OTP IDs from `newly_arrived_otps` (so they neither
        // re-pop nor steal the sole `allow_auto_copy = true` slot) while keeping them in
        // `live_otp_ids` / `seen_active_otp_ids` so subsequent expiry tracking stays intact.
        let mut newly_arrived_otps = Vec::new();
        for (rec, origin_name) in sorted_active_otps {
            // LocalPasteCaptured itself may have been dropped in the lag gap.
            // Keep the card and expiry tracking, but never manufacture an incoming OTP.
            if rec.origin_device_id == snapshot.local_device_id {
                self.note_local_otp_captured(rec.id);
                continue;
            }
            self.seen_active_otp_ids.insert(rec.id);
            if snapshot.otp_config.enabled
                && is_unconsumed_active_otp(&rec)
                && !snapshot.hud_dismissed_otp_ids.contains(&rec.id)
                && !self.live_delivered_otp_keys.contains_key(&rec.id)
                && self.delivered_otp_ids.insert(rec.id)
            {
                self.live_delivered_otp_keys
                    .insert(rec.id, otp_recency_key(&rec));
                newly_arrived_otps.push((rec, origin_name));
            }
        }

        let auto_copy_otp_id = newest_eligible_live.and_then(|(newest_id, newest_key)| {
            let is_newly_arrived = newly_arrived_otps.iter().any(|(rec, _)| rec.id == newest_id);
            let not_older_than_prior_live =
                max_prior_delivered_live_key.is_none_or(|prior_max| newest_key >= prior_max);
            (is_newly_arrived && not_older_than_prior_live).then_some(newest_id)
        });

        // 2. Do not push the entire newest-first snapshot through the live FIFO.
        // Its older tail would evict the newest dispatches still in the channel.
        let mut pending = HashSet::with_capacity(snapshot.pending_team_offers.len());
        let mut newly_arrived_team_offers = Vec::new();
        for offer in snapshot.pending_team_offers {
            let id = offer.dispatch_id.0;
            if pending.insert(id)
                && !self.delivered_pending_team_ids.contains(&id)
                && !self.delivered_team_offer_ids.contains(&id)
            {
                newly_arrived_team_offers.push(offer);
            }
        }
        self.delivered_pending_team_ids = pending;
        self.live_team_arrivals_since_snapshot = 0;

        // 3. Active & state-changed file transfers: always emit all active transfers plus any
        //    transfer whose status/bytes/completed_files changed during the lag window.
        let mut live_transfer_ids = HashSet::with_capacity(snapshot.transfers.len());
        let mut transfers_to_emit = Vec::new();
        for snap in snapshot.transfers {
            live_transfer_ids.insert(snap.transfer_id);
            let next_sig = (snap.status, snap.transferred_bytes, snap.completed_files);
            let changed = self.seen_transfer_states.get(&snap.transfer_id) != Some(&next_sig);
            self.seen_transfer_states.insert(snap.transfer_id, next_sig);
            if is_active_transfer_status(snap.status) || changed {
                transfers_to_emit.push(snap);
            }
        }
        self.seen_transfer_states
            .retain(|id, _| live_transfer_ids.contains(id));

        LagReconciliationPlan {
            skipped,
            otp_enabled: snapshot.otp_config.enabled,
            newly_arrived_otps,
            auto_copy_otp_id,
            expired_otp_ids,
            newly_arrived_team_offers,
            transfers_to_emit,
            spaces_state: snapshot.spaces_state,
            tray_attention: snapshot.tray_attention,
            sync_ambient_hud: true,
            refresh_tray: true,
            emit_teams_changed: true,
            emit_changed: true,
            emit_presence_lag: true,
        }
    }
}

// -----------------------------------------------------------------------------
// Non-Blocking Event Pump Loop & Sink Abstraction
// -----------------------------------------------------------------------------

/// Non-blocking sink invoked by [`run_engine_event_pump`].
///
/// Production (`TauriEventPumpSink`) dispatches all slow OS clipboard, SQLite, tray, and Ambient
/// HUD work onto dedicated background/coalesced workers so the broadcast receiver drains at full
/// speed and never stalls on clipboard locks or UI thread roundtrips.
pub(crate) trait EventPumpSink: Send + Sync {
    fn capture_reconciliation_snapshot(
        &self,
        seen_otp_ids: HashSet<Uuid>,
    ) -> impl Future<Output = LiveReconciliationSnapshot> + Send;

    fn on_otp_received(&self, record: PasteRecord, origin_device_name: String, allow_auto_copy: bool);
    fn on_otp_expired(&self, item_id: Uuid, is_otp: bool);
    fn on_otp_mutated(&self, item_id: Uuid, clear_and_emit_expired: bool);
    fn is_tracked_otp(&self, _item_id: Uuid) -> bool {
        false
    }
    fn on_remote_paste_received(&self, record: PasteRecord);
    fn on_local_paste_captured(&self, record: PasteRecord);
    fn on_transfer_updated(&self, snap: TransferSnapshot);
    fn team_batch(&self) -> &TeamOfferBatch;
    fn pending_team_offers(&self) -> Vec<TeamArrivalOfferSnapshot>;
    fn replay_team_offers(&self, ids: Vec<Uuid>) -> impl Future<Output = ()> + Send;
    fn on_team_offer_arrived(&self, offer: TeamArrivalOfferSnapshot);
    fn on_team_receipt_updated(&self, receipt: TeamDispatchBatchReceipt);
    fn on_spaces_changed(&self, spaces_state: SpacesState);
    fn on_teams_changed(&self);
    fn on_peer_discovery_changed(&self);
    fn on_sync_ambient_hud(&self);
    fn on_refresh_tray(&self);
    fn on_emit_presence_lag(&self, skipped: u64);
    fn on_emit_changed_debounced(&self);
    fn on_emit_changed_immediate(&self);
    fn on_channel_closed(&self, expected_shutdown: bool);
}

/// The single event pump registers IDs before fetching the live list. A
/// consent command can revoke a later ID while this batch emits.
/// No lock spans the engine lookup or an async consent operation.
#[derive(Default)]
pub(crate) struct TeamOfferBatch(std::sync::Mutex<TeamOfferState>);

#[derive(Default)]
struct TeamOfferState {
    pending: HashSet<Uuid>,
    responding: HashMap<Uuid, usize>,
}

/// An ID reservation, never a mutex guard. Release it on completion or cancellation.
pub(crate) struct TeamResponse<'a> {
    batch: &'a TeamOfferBatch,
    id: Uuid,
}

impl Drop for TeamResponse<'_> {
    fn drop(&mut self) {
        let mut state = crate::lock_unpoisoned(&self.batch.0);
        if let Some(count) = state.responding.get_mut(&self.id) {
            *count -= 1;
            if *count == 0 {
                state.responding.remove(&self.id);
            }
        }
    }
}

impl TeamOfferBatch {
    pub(crate) fn replay(
        &self,
        ids: Vec<Uuid>,
        mut load_offers: impl FnMut() -> Vec<TeamArrivalOfferSnapshot>,
        still_pending: impl Fn(&TeamArrivalOfferSnapshot) -> Option<bool>,
        mut notify: impl FnMut(TeamArrivalOfferSnapshot),
    ) {
        self.begin(ids);
        // A sender can cancel B while A is being delivered. Read the queue
        // once, then recheck each planned dispatch by primary key just before
        // emission. No batch lock is held during either storage operation.
        for offer in load_offers() {
            let id = offer.dispatch_id.0;
            let planned = crate::lock_unpoisoned(&self.0).pending.contains(&id);
            if !planned {
                continue;
            }
            // The tracker has already reserved this ID. A failed storage
            // lookup is not a rejection. Consult the current in-memory queue
            // again only on that error, so cancellation still wins.
            let pending = still_pending(&offer).unwrap_or_else(|| {
                load_offers()
                    .iter()
                    .any(|live| live.dispatch_id == offer.dispatch_id)
            });
            if pending {
                self.emit(id, || notify(offer));
            }
        }
    }

    fn begin(&self, ids: impl IntoIterator<Item = Uuid>) {
        let mut state = crate::lock_unpoisoned(&self.0);
        state.pending = ids
            .into_iter()
            .filter(|id| !state.responding.contains_key(id))
            .collect();
    }

    pub(crate) fn responding(&self, id: Uuid) -> TeamResponse<'_> {
        let mut state = crate::lock_unpoisoned(&self.0);
        state.pending.remove(&id);
        *state.responding.entry(id).or_default() += 1;
        TeamResponse { batch: self, id }
    }

    fn emit(&self, id: Uuid, notify: impl FnOnce()) -> bool {
        let mut state = crate::lock_unpoisoned(&self.0);
        if !state.pending.remove(&id) {
            return false;
        }
        notify();
        true
    }
}

pub(crate) fn team_offer_awaits_consent(
    engine: &UniSyncEngine,
    offer: &TeamArrivalOfferSnapshot,
) -> Option<bool> {
    use unisync_core::{TeamDispatchDirection, TeamDispatchStatus};
    // The wire handler persists cancellation before removing the in-memory offer.
    let row = engine.storage().get_team_dispatch(offer.dispatch_id).ok()?;
    Some(row.is_some_and(|row| {
        row.direction == TeamDispatchDirection::Incoming
            && row.status == TeamDispatchStatus::AwaitingConsent
            && row.team_circle_id == offer.team_circle_id
            && row.sender_device_id == offer.sender_device_id
            && row.sender_user_id == offer.sender_user_id
            && row
                .expires_at_ms
                .is_none_or(|expiry| expiry > crate::paste_stack::now_unix_ms().max(0) as u64)
    }))
}

fn deliver_live_team_offer<S: EventPumpSink>(
    tracker: &mut EventPumpTracker,
    sink: &S,
    id: Uuid,
) -> bool {
    if tracker.delivered_pending_team_ids.contains(&id)
        || tracker.delivered_team_offer_ids.contains(&id)
    {
        return false;
    }
    let batch = sink.team_batch();
    batch.begin([id]);
    let Some(offer) = sink
        .pending_team_offers()
        .into_iter()
        .find(|p| p.dispatch_id.0 == id)
    else {
        return false;
    };
    // Resolved broadcasts must not advance the FIFO or evict live deliveries.
    if !batch.emit(id, || sink.on_team_offer_arrived(offer)) {
        return false;
    }
    tracker.note_team_offer_arrived(id)
}

/// Applies every reconciled action in `plan` to `sink`.
pub(crate) async fn apply_lag_reconciliation<S: EventPumpSink>(
    plan: LagReconciliationPlan,
    sink: &S,
) {
    if plan.emit_presence_lag {
        sink.on_emit_presence_lag(plan.skipped);
    }

    for expired_id in plan.expired_otp_ids {
        sink.on_otp_expired(expired_id, true);
    }

    if plan.otp_enabled {
        // Replay oldest -> newest and allow auto-copy ONLY for `plan.auto_copy_otp_id`
        // (selected from the newest eligible live OTP before delivered-ID filtering) so an older
        // unseen code never overwrites a newer live verification code on the clipboard.
        for (record, origin_device_name) in plan.newly_arrived_otps {
            let allow_auto_copy = plan.auto_copy_otp_id == Some(record.id);
            sink.on_otp_received(record, origin_device_name, allow_auto_copy);
        }
    }

    if !plan.newly_arrived_team_offers.is_empty() {
        sink.replay_team_offers(
            plan.newly_arrived_team_offers
                .into_iter()
                .map(|offer| offer.dispatch_id.0)
                .collect(),
        )
        .await;
    }

    for snap in plan.transfers_to_emit {
        sink.on_transfer_updated(snap);
    }

    sink.on_spaces_changed(plan.spaces_state);

    if plan.emit_teams_changed {
        sink.on_teams_changed();
    }

    if plan.sync_ambient_hud {
        sink.on_sync_ambient_hud();
    }

    if plan.refresh_tray {
        sink.on_refresh_tray();
    }

    if plan.emit_changed {
        sink.on_emit_changed_immediate();
    }
}

/// Production desktop event pump driving `EngineEvent` fan-out, debounced UI refresh,
/// throttled transfer progress, and full anti-lag reconciliation on `RecvError::Lagged`.
pub(crate) async fn run_engine_event_pump<S: EventPumpSink>(
    mut rx: broadcast::Receiver<EngineEvent>,
    shutting_down: Arc<AtomicBool>,
    changed_debounce: Duration,
    transfer_throttle: Duration,
    sink: S,
) {
    let mut tracker = EventPumpTracker::new();
    let mut changed_dirty = false;
    let mut changed_deadline: Option<tokio::time::Instant> = None;
    let mut buffered_before_snapshot = 0usize;

    loop {
        let recv_event = match changed_deadline {
            Some(deadline) => {
                tokio::select! {
                    res = rx.recv() => Some(res),
                    _ = tokio::time::sleep_until(deadline) => {
                        changed_deadline = None;
                        if changed_dirty {
                            changed_dirty = false;
                            sink.on_emit_changed_debounced();
                        }
                        None
                    }
                }
            }
            None => Some(rx.recv().await),
        };

        let Some(res) = recv_event else {
            continue;
        };

        if shutting_down.load(Ordering::Acquire) {
            break;
        }

        // The snapshot already covers buffered Team offers and transfer updates.
        // Count every event so arrivals after the cutoff are still delivered.
        let covered_by_snapshot = buffered_before_snapshot > 0;
        buffered_before_snapshot = buffered_before_snapshot.saturating_sub(1);
        let mut mark_changed = false;
        match res {
            Ok(EngineEvent::OtpReceived {
                record,
                origin_device_name,
            }) => {
                if let Some(allow_auto_copy) = tracker.note_otp_received(&record) {
                    sink.on_otp_received(record, origin_device_name, allow_auto_copy);
                    sink.on_refresh_tray();
                }
                mark_changed = true;
            }
            Ok(EngineEvent::ItemExpired { item_id, is_otp }) => {
                if is_otp {
                    tracker.note_otp_ended(item_id);
                    sink.on_otp_expired(item_id, is_otp);
                    sink.on_sync_ambient_hud();
                    sink.on_refresh_tray();
                }
                mark_changed = true;
            }
            Ok(EngineEvent::ItemMutated(ref mutation)) => {
                if matches!(
                    mutation,
                    PasteMutation::ConsumeOtp { .. } | PasteMutation::DismissOtp { .. }
                ) || (matches!(mutation, PasteMutation::Delete { .. })
                    && (tracker.seen_active_otp_ids.contains(&mutation.item_id())
                        || sink.is_tracked_otp(mutation.item_id())))
                {
                    let mutated_id = mutation.item_id();
                    let clear_and_emit_expired = matches!(
                        mutation,
                        PasteMutation::DismissOtp { .. } | PasteMutation::Delete { .. }
                    );
                    if clear_and_emit_expired {
                        tracker.note_otp_ended(mutated_id);
                    } else {
                        tracker.note_otp_consumed(mutated_id);
                    }
                    sink.on_otp_mutated(mutated_id, clear_and_emit_expired);
                    sink.on_sync_ambient_hud();
                    sink.on_refresh_tray();
                }
                mark_changed = true;
            }
            Ok(EngineEvent::RemotePasteReceived(record)) => {
                sink.on_remote_paste_received(record);
                mark_changed = true;
            }
            Ok(EngineEvent::PeerConnected { .. })
            | Ok(EngineEvent::PeerDisconnected { .. })
            | Ok(EngineEvent::CircleUpdated { .. })
            | Ok(EngineEvent::PairingCompleted { .. })
            | Ok(EngineEvent::NearbyPairingChanged) => {
                sink.on_refresh_tray();
                mark_changed = true;
            }
            Ok(EngineEvent::PeerDiscovered(_)) => {
                mark_changed = true;
            }
            Ok(EngineEvent::PeerDiscoveryChanged) => {
                sink.on_peer_discovery_changed();
            }
            Ok(EngineEvent::FileTransferUpdated(snap)) => {
                if covered_by_snapshot {
                    // An older queued offer must not roll back a completed transfer
                    // or recreate a receipt the snapshot found already cleared.
                    continue;
                }
                let decision =
                    tracker.note_transfer_updated(&snap, Instant::now(), transfer_throttle);
                if decision.emit_transfer {
                    sink.on_transfer_updated(snap);
                }
                if decision.refresh_tray {
                    sink.on_refresh_tray();
                }
            }
            Ok(EngineEvent::LocalPasteCaptured(record)) => {
                let is_otp = record.otp_info.is_some() && !record.is_deleted;
                if is_otp {
                    tracker.note_local_otp_captured(record.id);
                }
                sink.on_local_paste_captured(record);
                if is_otp {
                    sink.on_sync_ambient_hud();
                    sink.on_refresh_tray();
                }
                mark_changed = true;
            }
            Ok(EngineEvent::TeamOfferArrived(offer)) => {
                // The sender awaits its wire ACK after insertion. An offer can
                // have been resolved during that wait, even after our snapshot.
                let id = offer.dispatch_id.0;
                if !covered_by_snapshot && deliver_live_team_offer(&mut tracker, &sink, id) {
                    if tracker.live_team_arrivals_since_snapshot >= MAX_DELIVERED_DEDUP_IDS {
                        let snapshot = sink.capture_reconciliation_snapshot(HashSet::new()).await;
                        tracker.checkpoint_team_deliveries(&snapshot.pending_team_offers);
                    }
                    sink.on_sync_ambient_hud();
                    sink.on_refresh_tray();
                }
                mark_changed = true;
            }
            Ok(EngineEvent::TeamReceiptUpdated(receipt)) => {
                sink.on_team_receipt_updated(receipt);
            }
            Ok(EngineEvent::SpacesChanged(spaces_state)) => {
                sink.on_spaces_changed(spaces_state);
                sink.on_sync_ambient_hud();
                mark_changed = true;
            }
            Ok(EngineEvent::TeamInboxChanged)
            | Ok(EngineEvent::TeamCirclesChanged)
            | Ok(EngineEvent::TeamNearbyJoinChanged) => {
                sink.on_teams_changed();
                sink.on_sync_ambient_hud();
                sink.on_refresh_tray();
                mark_changed = true;
            }
            Ok(EngineEvent::ClipboardDownloadPolicyChanged)
            | Ok(EngineEvent::ClipboardDownloadAvailabilityChanged(_))
            | Ok(_) => {
                mark_changed = true;
            }
            Err(broadcast::error::RecvError::Closed) => {
                let expected = shutting_down.load(Ordering::Acquire);
                if changed_dirty && !expected {
                    sink.on_emit_changed_debounced();
                }
                if !expected {
                    warn!("engine event stream closed while desktop host is still running");
                }
                sink.on_channel_closed(expected);
                break;
            }
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                warn!(
                    skipped,
                    "engine event stream lagged; reconciling active OTPs, pending Team offers, active transfers, Ambient HUD, tray, and UI state from live engine snapshot"
                );
                // Immediate full reconciliation supersedes any pending debounced refresh.
                changed_dirty = false;
                changed_deadline = None;
                buffered_before_snapshot = rx.len();
                let snapshot = sink
                    .capture_reconciliation_snapshot(tracker.seen_active_otp_ids.clone())
                    .await;
                if shutting_down.load(Ordering::Acquire) {
                    break;
                }
                let plan = tracker.reconcile_from_snapshot(skipped, snapshot);
                apply_lag_reconciliation(plan, &sink).await;
            }
        }

        if mark_changed {
            changed_dirty = true;
            if changed_deadline.is_none() {
                changed_deadline = Some(tokio::time::Instant::now() + changed_debounce);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lock_unpoisoned;
    use crate::tests::test_engine;
    use std::sync::Mutex;
    use unisync_core::{
        CreateTeamCircleParams, OtpCaptureInput, TeamArrivalOfferItem, TransferDirection,
    };
    use unisync_protocol::{
        DeviceId, DispatchId, HlcTimestamp, OtpChannel, OtpInfo, PasteRepresentation, PasteType,
        PlatformKind, TeamCircleId, UserId,
    };

    fn sample_otp_record_at(id: Uuid, code: &str, physical_ms: u64, logical: u32) -> PasteRecord {
        let dev = DeviceId([7u8; 16]);
        let stamp = HlcTimestamp::new(physical_ms, logical, dev);
        PasteRecord {
            id,
            origin_device_id: dev,
            created_hlc: stamp,
            updated_hlc: stamp,
            copied_hlc: None,
            primary_type: PasteType::Text,
            content_hash: [1u8; 32],
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Text,
                mime_type: "text/plain; charset=utf-8".into(),
                inline_data: Some(code.as_bytes().to_vec()),
                blob_ref: None,
                size_bytes: code.len() as u64,
            }],
            source_app_id: None,
            source_app_name: Some("Messages".into()),
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: Vec::new(),
            ocr_text: None,
            url_title: None,
            total_size_bytes: code.len() as u64,
            expires_at_ms: Some(u64::MAX),
            relay_seen: Vec::new(),
            otp_info: Some(OtpInfo {
                code: code.to_string(),
                normalized_code: code.to_string(),
                service_name: Some("GitHub".into()),
                domain_hint: Some("github.com".into()),
                channel: OtpChannel::Sms,
                sender_label: Some("GitHub".into()),
                confidence: 95,
                consumed_at_ms: None,
                badge_expires_at_ms: None,
            }),
        }
    }

    fn sample_otp_record(id: Uuid, code: &str) -> PasteRecord {
        sample_otp_record_at(id, code, 0, 0)
    }

    fn sample_plain_text_record(id: Uuid, text: &str) -> PasteRecord {
        let dev = DeviceId([7u8; 16]);
        let stamp = HlcTimestamp::zero(dev);
        PasteRecord {
            id,
            origin_device_id: dev,
            created_hlc: stamp,
            updated_hlc: stamp,
            copied_hlc: None,
            primary_type: PasteType::Text,
            content_hash: [2u8; 32],
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Text,
                mime_type: "text/plain; charset=utf-8".into(),
                inline_data: Some(text.as_bytes().to_vec()),
                blob_ref: None,
                size_bytes: text.len() as u64,
            }],
            source_app_id: None,
            source_app_name: Some("Notes".into()),
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: Vec::new(),
            ocr_text: None,
            url_title: None,
            total_size_bytes: text.len() as u64,
            expires_at_ms: None,
            relay_seen: Vec::new(),
            otp_info: None,
        }
    }

    fn sample_team_offer(dispatch_id: Uuid, circle_name: &str) -> TeamArrivalOfferSnapshot {
        TeamArrivalOfferSnapshot {
            dispatch_id: DispatchId(dispatch_id),
            team_circle_id: TeamCircleId([9u8; 16]),
            team_circle_name: circle_name.to_string(),
            team_circle_monogram: "DS".into(),
            sender_user_id: UserId([3u8; 16]),
            sender_display_name: "Alex".into(),
            sender_initials: "AL".into(),
            sender_device_id: DeviceId([4u8; 16]),
            sender_device_name: "Alex MacBook".into(),
            note: Some("Updated assets".into()),
            offered_at_ms: 1_000,
            expires_at_ms: Some(u64::MAX),
            total_bytes: 2048,
            items: vec![TeamArrivalOfferItem {
                item_index: 0,
                team_item_id: Uuid::now_v7(),
                primary_type: PasteType::Text,
                preview_text: "Design tokens".into(),
                file_name: None,
                total_size_bytes: 2048,
                thumbnail_bytes: None,
                marked_sensitive: false,
            }],
            has_sensitive_items: false,
        }
    }

    fn sample_transfer(
        id: Uuid,
        status: TransferStatus,
        transferred_bytes: u64,
        completed_files: u32,
    ) -> TransferSnapshot {
        TransferSnapshot {
            transfer_id: id,
            direction: TransferDirection::Incoming,
            peer_device_id: DeviceId([5u8; 16]),
            peer_device_name: "Pixel 9".into(),
            entries: Vec::new(),
            total_files: 2,
            completed_files,
            total_bytes: 10_000,
            transferred_bytes,
            bytes_per_sec: 1_000,
            eta_secs: Some(5),
            current_file: Some("archive.zip".into()),
            status,
            note: None,
            save_dir: None,
            saved_paths: Vec::new(),
            error: None,
            created_at_ms: 1_000,
            updated_at_ms: 2_000,
        }
    }

    #[derive(Default)]
    struct RecordedEvents {
        otp_arrivals: Vec<(Uuid, String)>,
        otp_arrival_details: Vec<(Uuid, String, bool)>,
        simulated_clipboard_code: Option<String>,
        local_captures: Vec<Uuid>,
        otp_expired: Vec<(Uuid, bool)>,
        otp_mutated: Vec<(Uuid, bool)>,
        team_offers: Vec<Uuid>,
        transfers: Vec<(Uuid, TransferStatus, u64)>,
        spaces_changed: usize,
        teams_changed: usize,
        ambient_hud_syncs: usize,
        tray_refreshes: usize,
        presence_lags: Vec<u64>,
        changed_debounced: usize,
        changed_immediate: usize,
        closed_events: Vec<bool>,
    }

    struct RecordingPumpSink {
        team_batch: TeamOfferBatch,
        recorded: Arc<Mutex<RecordedEvents>>,
        next_snapshot: Arc<Mutex<Option<LiveReconciliationSnapshot>>>,
        engine_for_live_capture: Option<Arc<UniSyncEngine>>,
        tracked_clipboard_otps: Arc<Mutex<Vec<Uuid>>>,
        debounced_tx: tokio::sync::watch::Sender<usize>,
    }

    impl RecordingPumpSink {
        fn with_static_snapshot_and_watch(
            snapshot: LiveReconciliationSnapshot,
        ) -> (
            Self,
            Arc<Mutex<RecordedEvents>>,
            tokio::sync::watch::Receiver<usize>,
        ) {
            let recorded = Arc::new(Mutex::new(RecordedEvents::default()));
            let (debounced_tx, debounced_rx) = tokio::sync::watch::channel(0usize);
            let sink = Self {
                team_batch: TeamOfferBatch::default(),
                recorded: Arc::clone(&recorded),
                next_snapshot: Arc::new(Mutex::new(Some(snapshot))),
                engine_for_live_capture: None,
                tracked_clipboard_otps: Arc::new(Mutex::new(Vec::new())),
                debounced_tx,
            };
            (sink, recorded, debounced_rx)
        }

        fn with_static_snapshot(
            snapshot: LiveReconciliationSnapshot,
        ) -> (Self, Arc<Mutex<RecordedEvents>>) {
            let (sink, recorded, _rx) = Self::with_static_snapshot_and_watch(snapshot);
            (sink, recorded)
        }

        fn with_live_engine(
            engine: Arc<UniSyncEngine>,
            tracked_clipboard_otps: Arc<Mutex<Vec<Uuid>>>,
        ) -> (Self, Arc<Mutex<RecordedEvents>>) {
            let recorded = Arc::new(Mutex::new(RecordedEvents::default()));
            let (debounced_tx, _debounced_rx) = tokio::sync::watch::channel(0usize);
            let sink = Self {
                team_batch: TeamOfferBatch::default(),
                recorded: Arc::clone(&recorded),
                next_snapshot: Arc::new(Mutex::new(None)),
                engine_for_live_capture: Some(engine),
                tracked_clipboard_otps,
                debounced_tx,
            };
            (sink, recorded)
        }
    }

    impl EventPumpSink for RecordingPumpSink {
        async fn capture_reconciliation_snapshot(
            &self,
            mut seen_otp_ids: HashSet<Uuid>,
        ) -> LiveReconciliationSnapshot {
            if let Some(ref eng) = self.engine_for_live_capture {
                seen_otp_ids.extend(
                    lock_unpoisoned(&self.tracked_clipboard_otps)
                        .iter()
                        .copied(),
                );
                return LiveReconciliationSnapshot::capture(eng, seen_otp_ids, HashSet::new());
            }
            lock_unpoisoned(&self.next_snapshot)
                .clone()
                .expect("test snapshot must be seeded")
        }

        fn on_otp_received(
            &self,
            record: PasteRecord,
            origin_device_name: String,
            allow_auto_copy: bool,
        ) {
            let mut rec = lock_unpoisoned(&self.recorded);
            let code = record
                .otp_info
                .as_ref()
                .map(|o| o.normalized_code.clone())
                .unwrap_or_default();
            if allow_auto_copy {
                rec.simulated_clipboard_code = Some(code.clone());
            }
            rec.otp_arrivals.push((record.id, origin_device_name));
            rec.otp_arrival_details
                .push((record.id, code, allow_auto_copy));
        }

        fn on_otp_expired(&self, item_id: Uuid, is_otp: bool) {
            lock_unpoisoned(&self.recorded)
                .otp_expired
                .push((item_id, is_otp));
        }

        fn on_otp_mutated(&self, item_id: Uuid, clear_and_emit_expired: bool) {
            lock_unpoisoned(&self.recorded)
                .otp_mutated
                .push((item_id, clear_and_emit_expired));
        }

        fn on_remote_paste_received(&self, _record: PasteRecord) {}

        fn on_local_paste_captured(&self, record: PasteRecord) {
            lock_unpoisoned(&self.recorded)
                .local_captures
                .push(record.id);
        }

        fn on_transfer_updated(&self, snap: TransferSnapshot) {
            lock_unpoisoned(&self.recorded).transfers.push((
                snap.transfer_id,
                snap.status,
                snap.transferred_bytes,
            ));
        }

        fn team_batch(&self) -> &TeamOfferBatch {
            &self.team_batch
        }

        fn pending_team_offers(&self) -> Vec<TeamArrivalOfferSnapshot> {
            if let Some(engine) = &self.engine_for_live_capture {
                return engine.list_pending_team_offers();
            }
            lock_unpoisoned(&self.next_snapshot)
                .as_ref()
                .unwrap()
                .pending_team_offers
                .clone()
        }

        async fn replay_team_offers(&self, ids: Vec<Uuid>) {
            self.team_batch.replay(
                ids,
                || self.pending_team_offers(),
                |offer| match &self.engine_for_live_capture {
                    Some(engine) => team_offer_awaits_consent(engine, offer),
                    None => Some(true),
                },
                |offer| self.on_team_offer_arrived(offer),
            );
        }

        fn on_team_offer_arrived(&self, offer: TeamArrivalOfferSnapshot) {
            lock_unpoisoned(&self.recorded)
                .team_offers
                .push(offer.dispatch_id.0);
        }

        fn on_team_receipt_updated(&self, _receipt: TeamDispatchBatchReceipt) {}

        fn on_spaces_changed(&self, _spaces_state: SpacesState) {
            lock_unpoisoned(&self.recorded).spaces_changed += 1;
        }

        fn on_teams_changed(&self) {
            lock_unpoisoned(&self.recorded).teams_changed += 1;
        }

        fn on_peer_discovery_changed(&self) {}

        fn on_sync_ambient_hud(&self) {
            lock_unpoisoned(&self.recorded).ambient_hud_syncs += 1;
        }

        fn on_refresh_tray(&self) {
            lock_unpoisoned(&self.recorded).tray_refreshes += 1;
        }

        fn on_emit_presence_lag(&self, skipped: u64) {
            lock_unpoisoned(&self.recorded).presence_lags.push(skipped);
        }

        fn on_emit_changed_debounced(&self) {
            let count = {
                let mut rec = lock_unpoisoned(&self.recorded);
                rec.changed_debounced += 1;
                rec.changed_debounced
            };
            let _ = self.debounced_tx.send(count);
        }

        fn on_emit_changed_immediate(&self) {
            lock_unpoisoned(&self.recorded).changed_immediate += 1;
        }

        fn on_channel_closed(&self, expected_shutdown: bool) {
            lock_unpoisoned(&self.recorded)
                .closed_events
                .push(expected_shutdown);
        }
    }

    #[test]
    fn close_to_tray_and_lifecycle_invariants_keep_background_alive_across_platforms() {
        // Closing `main` or `quick-overlay` while not shutting down MUST be intercepted (hide).
        assert!(should_prevent_window_close(MAIN_WINDOW_LABEL, false));
        assert!(should_prevent_window_close(QUICK_OVERLAY_LABEL, false));
        // Ephemeral windows may close/GC cleanly; explicit shutdown allows all windows to close.
        assert!(!should_prevent_window_close(AMBIENT_HUD_LABEL, false));
        assert!(!should_prevent_window_close(SHELF_POPOVER_LABEL, false));
        assert!(!should_prevent_window_close(MAIN_WINDOW_LABEL, true));
        assert!(!should_prevent_window_close(QUICK_OVERLAY_LABEL, true));

        // Implicit last-window-destroyed exit (`code: None`) MUST be prevented while running.
        assert!(should_prevent_exit_request(None, false));
        // Explicit quit (`app.exit(0)` -> `code: Some(0)`) or shutdown flag MUST exit cleanly.
        assert!(!should_prevent_exit_request(Some(0), false));
        assert!(!should_prevent_exit_request(None, true));
        assert!(!should_prevent_exit_request(Some(0), true));

        // macOS Dock click (`Reopen`) must restore `main` even when `ambient-hud` is visible.
        assert!(should_show_main_on_macos_reopen(false, false, false));
        assert!(should_show_main_on_macos_reopen(true, false, false));
        assert!(should_show_main_on_macos_reopen(true, true, true));
        assert!(!should_show_main_on_macos_reopen(true, true, false));

        // Only `main` focus consumes `pending_ui_refresh`; overlay focus must NOT clear it.
        assert!(should_consume_pending_ui_refresh_on_focus(MAIN_WINDOW_LABEL));
        assert!(!should_consume_pending_ui_refresh_on_focus(QUICK_OVERLAY_LABEL));
        assert!(!should_consume_pending_ui_refresh_on_focus(AMBIENT_HUD_LABEL));
        assert!(!should_consume_pending_ui_refresh_on_focus(SHELF_POPOVER_LABEL));

        // Debounced `unisync://changed` while `main` is hidden still updates visible overlays.
        assert_eq!(
            changed_emission_plan(false, &[]),
            ChangedEmissionPlan::EmitGlobal
        );
        assert_eq!(
            changed_emission_plan(true, &[]),
            ChangedEmissionPlan::DeferMainAndEmitVisibleOverlays(vec![])
        );
        assert_eq!(
            changed_emission_plan(true, &[QUICK_OVERLAY_LABEL, AMBIENT_HUD_LABEL]),
            ChangedEmissionPlan::DeferMainAndEmitVisibleOverlays(vec![
                QUICK_OVERLAY_LABEL,
                AMBIENT_HUD_LABEL,
            ])
        );
    }

    #[test]
    fn tray_attention_formatting_preserves_idle_labels_and_surfaces_pending_arrivals() {
        let idle = TrayAttentionSnapshot::default();
        assert_eq!(idle.attention_badge_count(), 0);
        assert_eq!(macos_tray_badge_title(&idle), None);
        assert_eq!(
            format_tray_with_attention(
                "Connected · 2 peers online".into(),
                "UniSync — 2 peers online".into(),
                &idle,
            ),
            (
                "Connected · 2 peers online".to_string(),
                "UniSync — 2 peers online".to_string(),
            )
        );

        let arrivals = TrayAttentionSnapshot {
            incoming_pairing_from: None,
            active_otp_count: 1,
            pending_team_offers: 2,
            pending_team_joins: 0,
            active_transfers: 1,
        };
        assert_eq!(arrivals.attention_badge_count(), 4);
        assert_eq!(macos_tray_badge_title(&arrivals).as_deref(), Some(" 4"));
        let (lbl, tip) = format_tray_with_attention(
            "Connected · 1 peer online".into(),
            "UniSync — 1 peer online".into(),
            &arrivals,
        );
        assert_eq!(
            lbl,
            "Connected · 1 peer online · 1 code · 2 team offers · 1 transfer"
        );
        assert_eq!(
            tip,
            "UniSync — 1 peer online · 1 code · 2 team offers · 1 transfer"
        );

        let pairing = TrayAttentionSnapshot {
            incoming_pairing_from: Some("PraBookPro".into()),
            active_otp_count: 1,
            pending_team_offers: 0,
            pending_team_joins: 0,
            active_transfers: 0,
        };
        assert_eq!(pairing.attention_badge_count(), 2);
        let (p_lbl, p_tip) = format_tray_with_attention(
            "Listening".into(),
            "UniSync — Listening".into(),
            &pairing,
        );
        assert_eq!(p_lbl, "Pairing request from PraBookPro · 1 code");
        assert_eq!(p_tip, "UniSync — Pairing request from PraBookPro · 1 code");
    }

    #[test]
    fn missing_otp_rows_require_confirmed_expiry_even_when_the_page_read_fails() {
        let active = Uuid::now_v7();
        let unknown = Uuid::now_v7();
        let expired = Uuid::now_v7();
        let inactive = confirmed_inactive_otps(
            HashSet::from([active, unknown, expired]),
            &HashSet::new(),
            |id| (id != unknown).then_some(id == active),
        );
        assert_eq!(inactive, vec![expired]);
    }

    #[test]
    fn tracker_lag_reconciliation_recovers_otps_team_offers_transfers_and_expires_stale_items() {
        let mut tracker = EventPumpTracker::new();
        let otp_seen = Uuid::now_v7();
        let otp_missed = Uuid::now_v7();
        let otp_expired_seen = Uuid::now_v7();
        let otp_expired_tracked = Uuid::now_v7();
        let offer_seen = Uuid::now_v7();
        let offer_missed = Uuid::now_v7();
        let xfer_active = Uuid::now_v7();
        let xfer_completed_in_lag = Uuid::now_v7();
        let xfer_already_completed = Uuid::now_v7();

        let now = Instant::now();
        tracker.note_otp_received(&sample_otp_record(otp_seen, "111111"));
        tracker.note_otp_received(&sample_otp_record(otp_expired_seen, "000000"));
        tracker.note_team_offer_arrived(offer_seen);
        let d1 = tracker.note_transfer_updated(
            &sample_transfer(xfer_completed_in_lag, TransferStatus::Transferring, 4_000, 0),
            now,
            Duration::from_millis(120),
        );
        assert!(d1.emit_transfer && d1.refresh_tray);
        let d2 = tracker.note_transfer_updated(
            &sample_transfer(xfer_already_completed, TransferStatus::Completed, 10_000, 2),
            now,
            Duration::from_millis(120),
        );
        assert!(d2.emit_transfer);

        let snapshot = LiveReconciliationSnapshot {
            local_device_id: DeviceId([0; 16]),
            otp_config: OtpConfig::default(),
            active_otps: vec![
                (sample_otp_record(otp_seen, "111111"), "iPhone".into()),
                (sample_otp_record(otp_missed, "654321"), "Pixel".into()),
            ],
            inactive_otp_ids: vec![otp_expired_seen, otp_expired_tracked],
            hud_dismissed_otp_ids: HashSet::new(),
            pending_team_offers: vec![
                sample_team_offer(offer_seen, "Core"),
                sample_team_offer(offer_missed, "Design"),
            ],
            transfers: vec![
                sample_transfer(xfer_active, TransferStatus::Offered, 0, 0),
                sample_transfer(xfer_completed_in_lag, TransferStatus::Completed, 10_000, 2),
                sample_transfer(xfer_already_completed, TransferStatus::Completed, 10_000, 2),
            ],
            spaces_state: SpacesState::default(),
            tray_attention: TrayAttentionSnapshot {
                incoming_pairing_from: None,
                active_otp_count: 2,
                pending_team_offers: 2,
                pending_team_joins: 0,
                active_transfers: 1,
            },
        };

        let plan = tracker.reconcile_from_snapshot(42, snapshot.clone());
        assert_eq!(plan.skipped, 42);
        assert!(plan.otp_enabled);
        assert!(plan.sync_ambient_hud);
        assert!(plan.refresh_tray);
        assert!(plan.emit_teams_changed);
        assert!(plan.emit_changed);
        assert!(plan.emit_presence_lag);

        // Only unseen OTP surfaced as new arrival; both expired seen & clipboard-tracked OTPs expired.
        assert_eq!(plan.newly_arrived_otps.len(), 1);
        assert_eq!(plan.newly_arrived_otps[0].0.id, otp_missed);
        assert_eq!(plan.newly_arrived_otps[0].1, "Pixel");
        assert!(plan.expired_otp_ids.contains(&otp_expired_seen));
        assert!(plan.expired_otp_ids.contains(&otp_expired_tracked));
        assert!(!plan.expired_otp_ids.contains(&otp_seen));

        // Only unseen pending Team offer surfaced as new `unisync://team-offer`.
        assert_eq!(plan.newly_arrived_team_offers.len(), 1);
        assert_eq!(plan.newly_arrived_team_offers[0].dispatch_id.0, offer_missed);

        // Active transfer AND transfer completed during lag are emitted; unchanged old completed is skipped.
        let emitted_xfer_ids: Vec<Uuid> =
            plan.transfers_to_emit.iter().map(|t| t.transfer_id).collect();
        assert!(emitted_xfer_ids.contains(&xfer_active));
        assert!(emitted_xfer_ids.contains(&xfer_completed_in_lag));
        assert!(!emitted_xfer_ids.contains(&xfer_already_completed));

        // A second lag with identical live state does NOT re-announce already-seen OTPs or offers,
        // while STILL reconciling active transfers, Ambient HUD, tray, and `unisync://changed`.
        let second = tracker.reconcile_from_snapshot(
            5,
            LiveReconciliationSnapshot {
                inactive_otp_ids: Vec::new(),
                ..snapshot
            },
        );
        assert!(second.newly_arrived_otps.is_empty());
        assert!(second.expired_otp_ids.is_empty());
        assert!(second.newly_arrived_team_offers.is_empty());
        assert_eq!(second.transfers_to_emit.len(), 1);
        assert_eq!(second.transfers_to_emit[0].transfer_id, xfer_active);
        assert!(second.sync_ambient_hud);
        assert!(second.refresh_tray);
        assert!(second.emit_changed);
    }

    #[tokio::test]
    async fn broadcast_overflow_lag_reconciles_all_arrivals_and_handles_closed_cleanly() {
        let (tx, rx) = broadcast::channel::<EngineEvent>(4);
        let otp_id = Uuid::now_v7();
        let expired_otp_id = Uuid::now_v7();
        let offer_id = Uuid::now_v7();
        let xfer_id = Uuid::now_v7();

        let snapshot = LiveReconciliationSnapshot {
            local_device_id: DeviceId([0; 16]),
            otp_config: OtpConfig::default(),
            active_otps: vec![(sample_otp_record(otp_id, "904218"), "Work iPhone".into())],
            inactive_otp_ids: vec![expired_otp_id],
            hud_dismissed_otp_ids: HashSet::new(),
            pending_team_offers: vec![sample_team_offer(offer_id, "Release Squad")],
            transfers: vec![sample_transfer(
                xfer_id,
                TransferStatus::Transferring,
                5_000,
                1,
            )],
            spaces_state: SpacesState::default(),
            tray_attention: TrayAttentionSnapshot {
                incoming_pairing_from: None,
                active_otp_count: 1,
                pending_team_offers: 1,
                pending_team_joins: 0,
                active_transfers: 1,
            },
        };
        let (sink, recorded) = RecordingPumpSink::with_static_snapshot(snapshot);
        let shutting_down = Arc::new(AtomicBool::new(false));

        // Overflow the 4-slot channel BEFORE polling so `rx.recv()` is guaranteed to hit `Lagged`.
        for _ in 0..14 {
            let _ = tx.send(EngineEvent::PeerDiscoveryChanged);
        }
        // Still in the buffer when lag is detected. One transfer advanced in the
        // snapshot, the other was cleared before the snapshot was collected.
        for id in [xfer_id, Uuid::now_v7()] {
            let _ = tx.send(EngineEvent::FileTransferUpdated(sample_transfer(
                id, TransferStatus::Offered, 0, 0,
            )));
        }
        drop(tx);

        run_engine_event_pump(
            rx,
            Arc::clone(&shutting_down),
            Duration::from_millis(10),
            Duration::from_millis(120),
            sink,
        )
        .await;

        let rec = lock_unpoisoned(&recorded);
        assert_eq!(rec.presence_lags, vec![12]);
        assert_eq!(rec.otp_arrivals, vec![(otp_id, "Work iPhone".to_string())]);
        assert_eq!(rec.otp_expired, vec![(expired_otp_id, true)]);
        assert_eq!(rec.team_offers, vec![offer_id]);
        assert_eq!(
            rec.transfers,
            vec![(xfer_id, TransferStatus::Transferring, 5_000)]
        );
        assert!(rec.spaces_changed >= 1);
        assert!(rec.teams_changed >= 1);
        assert!(rec.ambient_hud_syncs >= 1);
        assert!(rec.tray_refreshes >= 1);
        assert!(rec.changed_immediate >= 1);
        assert_eq!(rec.closed_events, vec![false]);
    }

    #[tokio::test]
    async fn real_engine_lag_refreshes_local_otp_without_incoming_copy_and_clears_when_burned() {
        let (_dir, engine) = test_engine("Desktop-Lag-QA", PlatformKind::Windows).await;
        let _team = engine
            .create_team_circle(CreateTeamCircleParams {
                name: "Ops".into(),
                ..Default::default()
            })
            .expect("create team circle");

        engine
            .set_otp_config(OtpConfig {
                enabled: true,
                auto_copy_incoming: true,
                ..Default::default()
            })
            .expect("enable incoming auto-copy");
        let otp = engine
            .capture_otp(OtpCaptureInput {
                raw_text: "Your Stripe security code is 731904".into(),
                title: Some("Stripe".into()),
                sender: Some("Stripe".into()),
                app_id: Some("com.apple.MobileSMS".into()),
                app_name: Some("Messages".into()),
                channel: OtpChannel::Sms,
                received_at_ms: 0,
            })
            .await
            .expect("capture otp")
            .expect("otp record");

        let tracked = Arc::new(Mutex::new(vec![otp.id]));
        let (tx, rx) = broadcast::channel::<EngineEvent>(2);
        let (sink, recorded) = RecordingPumpSink::with_live_engine(
            Arc::clone(&engine),
            Arc::clone(&tracked),
        );
        let shutting_down = Arc::new(AtomicBool::new(false));
        let pump_handle = tokio::spawn(run_engine_event_pump(
            rx,
            Arc::clone(&shutting_down),
            Duration::from_millis(10),
            Duration::from_millis(120),
            sink,
        ));

        // 1. Trigger a real broadcast overflow -> live engine snapshot reconciles active OTP.
        for _ in 0..8 {
            let _ = tx.send(EngineEvent::PeerDiscoveryChanged);
        }
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let ready = {
                    let rec = lock_unpoisoned(&recorded);
                    rec.ambient_hud_syncs > 0 && rec.tray_refreshes > 0 && rec.changed_immediate > 0
                };
                if ready {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("lag reconciliation must discover live engine OTP");

        {
            let rec = lock_unpoisoned(&recorded);
            assert!(
                rec.otp_arrivals.is_empty(),
                "local capture is never incoming"
            );
            assert!(rec.ambient_hud_syncs >= 1);
            assert!(rec.tray_refreshes >= 1);
            assert!(rec.changed_immediate >= 1);
        }

        // 2. Burn the OTP and trigger a second lag -> reconciliation must detect expiry & clear.
        assert!(engine.consume_otp(otp.id, true).await.expect("burn otp"));
        for _ in 0..8 {
            let _ = tx.send(EngineEvent::PeerDiscoveryChanged);
        }
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if !lock_unpoisoned(&recorded).otp_expired.is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("lag reconciliation must detect burned OTP expiry");

        {
            let rec = lock_unpoisoned(&recorded);
            assert!(rec.otp_arrivals.is_empty());
            assert_eq!(rec.otp_expired, vec![(otp.id, true)]);
        }

        shutting_down.store(true, Ordering::Release);
        drop(tx);
        pump_handle.await.expect("pump task exited cleanly");
        engine.shutdown();
    }

    #[tokio::test]
    async fn real_paired_engines_lag_recovery_reconciles_otp_team_offer_file_transfer_and_tray() {
        use std::net::{IpAddr, Ipv4Addr, SocketAddr};
        use unisync_core::{
            ClipboardProbe, EngineConfig, TeamDispatchPlan, TeamDispatchRoute,
        };
        use unisync_protocol::{PairingMode, SpaceId};

        let sender_dir = tempfile::tempdir().expect("sender dir");
        let receiver_dir = tempfile::tempdir().expect("receiver dir");

        let mut sender_cfg = EngineConfig::default_for(
            sender_dir.path().to_path_buf(),
            "Sender Mac".into(),
            PlatformKind::MacOs,
        );
        sender_cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        sender_cfg.enable_mdns = false;
        sender_cfg.enable_iroh = false;
        sender_cfg.url_previews_enabled = false;
        let sender = UniSyncEngine::start(sender_cfg).await.expect("start sender");

        let mut receiver_cfg = EngineConfig::default_for(
            receiver_dir.path().to_path_buf(),
            "Receiver PC".into(),
            PlatformKind::Windows,
        );
        receiver_cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        receiver_cfg.enable_mdns = false;
        receiver_cfg.enable_iroh = false;
        receiver_cfg.url_previews_enabled = false;
        // Keep incoming file offers pending in `TransferStatus::Offered` to exercise offer recovery.
        receiver_cfg.auto_accept_file_transfers = false;
        let receiver = UniSyncEngine::start(receiver_cfg)
            .await
            .expect("start receiver");

        // 1. Pair sender and receiver for direct file transfer.
        let pair_offer = sender
            .start_pairing_acceptor(PairingMode::Pin6, 60)
            .expect("start pairing");
        receiver
            .pair_with_pin(sender.local_quic_addr(), &pair_offer.pin6.expect("pin6"))
            .await
            .expect("pair with pin");

        // 2. Create Team Circle on sender & join receiver.
        let circle = sender
            .create_team_circle(CreateTeamCircleParams {
                name: "Launch War Room".into(),
                ..Default::default()
            })
            .expect("create team circle");
        receiver
            .join_team_circle_room_code(
                circle.team_circle_id,
                sender.local_quic_addr(),
                &circle.room_code.expect("room code"),
            )
            .await
            .expect("join team circle");

        let circles = sender.list_team_circles().expect("list team circles");
        let joined_circle = circles
            .iter()
            .find(|c| c.team_circle_id == circle.team_circle_id)
            .expect("circle present");
        let recipient_user_id = joined_circle
            .members
            .iter()
            .find(|m| !m.is_self && m.devices.iter().any(|d| d.device_id == receiver.device_id()))
            .map(|m| m.user_id)
            .expect("receiver user id in team circle");

        // 3. Dispatch a real Team item offer to receiver.
        let clip = sender
            .capture_manual_text(
                "Release checklist v2.4".into(),
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .expect("capture clip")
            .expect("clip stored");
        let _ = sender
            .set_clip_space(clip.id, SpaceId::Work)
            .await
            .expect("assign work space");
        let fresh_clip = sender
            .storage()
            .get_item(clip.id)
            .expect("reload clip")
            .expect("clip present");
        let space_info = sender
            .get_item_space_info(clip.id)
            .expect("space info");
        let review_version =
            UniSyncEngine::team_clip_review_version(&fresh_clip, space_info.space_id);
        let mut review_versions = HashMap::new();
        review_versions.insert(clip.id, review_version);
        let plan = TeamDispatchPlan {
            team_circle_id: circle.team_circle_id,
            ttl_secs: 300,
            routes: vec![TeamDispatchRoute {
                recipient_user_id,
                recipient_device_ids: vec![receiver.device_id()],
                item_ids: vec![clip.id],
                note: Some("Please review".into()),
                overridden_secret_item_ids: Vec::new(),
            }],
        };
        let _receipt = sender
            .dispatch_reviewed_team_batch(plan, review_versions, SpaceId::Work)
            .await
            .expect("dispatch team batch");

        // 4. Send a real file offer to receiver (stays Offered because auto_accept is false).
        let payload_path = sender_dir.path().join("build-notes.txt");
        std::fs::write(&payload_path, b"release artifacts ready").expect("write temp file");
        let send_results = sender
            .send_files_with_results(
                vec![receiver.device_id()],
                vec![payload_path],
                Some("Release notes".into()),
            )
            .await;
        assert_eq!(send_results.len(), 1);
        assert!(send_results[0].1.is_ok(), "file offer must succeed");

        // 5. Seed a genuine sender-originated record on the receiver. A local
        // receiver capture must never be announced as an incoming OTP.
        let otp = sender
            .capture_otp(OtpCaptureInput {
                raw_text: "Your Apple ID code is 519204".into(),
                title: Some("Apple".into()),
                sender: Some("Apple".into()),
                app_id: Some("com.apple.MobileSMS".into()),
                app_name: Some("Messages".into()),
                channel: OtpChannel::Sms,
                received_at_ms: 0,
            })
            .await
            .expect("capture otp")
            .expect("otp stored");

        receiver
            .storage()
            .insert_or_merge_paste(&otp, &[], false)
            .unwrap();
        assert_ne!(otp.origin_device_id, receiver.device_id());

        // Wait until receiver holds BOTH the pending Team offer AND the offered file transfer.
        let (expected_offer_id, expected_transfer_id) =
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    let offers = receiver.list_pending_team_offers();
                    let transfers = receiver.list_transfers();
                    let offered_xfer = transfers
                        .iter()
                        .find(|t| t.status == TransferStatus::Offered);
                    if let (Some(offer), Some(xfer)) = (offers.first(), offered_xfer) {
                        break (offer.dispatch_id.0, xfer.transfer_id);
                    }
                    tokio::time::sleep(Duration::from_millis(30)).await;
                }
            })
            .await
            .expect("receiver should hold live pending Team offer and Offered file transfer");

        // Verify live TrayAttentionSnapshot reflects all three live arrivals cleanly.
        let attention = TrayAttentionSnapshot::collect(&receiver);
        assert_eq!(attention.active_otp_count, 1);
        assert_eq!(attention.pending_team_offers, 1);
        assert_eq!(attention.active_transfers, 1);
        assert_eq!(attention.attention_badge_count(), 3);
        let (_, tip) = format_tray_with_attention(
            "Connected · 1 peer online".into(),
            "UniSync — 1 peer online".into(),
            &attention,
        );
        assert!(tip.contains("1 code"), "tooltip must mention active verification code: {tip}");
        assert!(
            tip.contains("1 team offer"),
            "tooltip must mention pending team offer: {tip}"
        );
        assert!(
            tip.contains("1 transfer"),
            "tooltip must mention active transfer: {tip}"
        );

        // 6. Overflow a real broadcast channel BEFORE polling so the pump hits `RecvError::Lagged`
        //    and reconciles EVERY live arrival from `receiver`.
        let (tx, rx) = broadcast::channel::<EngineEvent>(2);
        for _ in 0..10 {
            let _ = tx.send(EngineEvent::PeerDiscoveryChanged);
        }
        drop(tx);

        let (sink, recorded) = RecordingPumpSink::with_live_engine(
            Arc::clone(&receiver),
            Arc::new(Mutex::new(Vec::new())),
        );
        run_engine_event_pump(
            rx,
            Arc::new(AtomicBool::new(false)),
            Duration::from_millis(10),
            Duration::from_millis(120),
            sink,
        )
        .await;

        let rec = lock_unpoisoned(&recorded);
        assert_eq!(rec.presence_lags, vec![8]);
        assert!(
            rec.otp_arrivals.iter().any(|(id, _)| *id == otp.id),
            "lag recovery must surface active OTP"
        );
        assert!(
            rec.team_offers.contains(&expected_offer_id),
            "lag recovery must surface pending Team offer"
        );
        assert!(
            rec.transfers
                .iter()
                .any(|(id, st, _)| *id == expected_transfer_id && *st == TransferStatus::Offered),
            "lag recovery must surface offered file transfer"
        );
        assert!(rec.teams_changed >= 1);
        assert!(rec.spaces_changed >= 1);
        assert!(rec.ambient_hud_syncs >= 1);
        assert!(rec.tray_refreshes >= 1);
        assert!(rec.changed_immediate >= 1);

        sender.shutdown();
        receiver.shutdown();
    }

    #[tokio::test]
    async fn otp_disabled_in_lag_reconciliation_still_expires_tracked_otps_and_syncs_all_other_state() {
        let mut tracker = EventPumpTracker::new();
        let active_id = Uuid::now_v7();
        let stale_tracked_id = Uuid::now_v7();
        let offer_id = Uuid::now_v7();

        let otp_cfg = OtpConfig {
            enabled: false,
            ..Default::default()
        };

        let snapshot = LiveReconciliationSnapshot {
            local_device_id: DeviceId([0; 16]),
            otp_config: otp_cfg,
            active_otps: vec![(sample_otp_record(active_id, "123456"), "Phone".into())],
            inactive_otp_ids: vec![stale_tracked_id],
            hud_dismissed_otp_ids: HashSet::new(),
            pending_team_offers: vec![sample_team_offer(offer_id, "Ops")],
            transfers: Vec::new(),
            spaces_state: SpacesState::default(),
            tray_attention: TrayAttentionSnapshot::default(),
        };

        let plan = tracker.reconcile_from_snapshot(9, snapshot.clone());
        let (sink, recorded) = RecordingPumpSink::with_static_snapshot(snapshot);
        apply_lag_reconciliation(plan, &sink).await;

        let rec = lock_unpoisoned(&recorded);
        assert!(
            rec.otp_arrivals.is_empty(),
            "disabled OTP config must suppress new otp-arrival emissions"
        );
        assert_eq!(
            rec.otp_expired,
            vec![(stale_tracked_id, true)],
            "previously tracked expired OTPs must still be cleared"
        );
        assert_eq!(rec.team_offers, vec![offer_id]);
        assert_eq!(rec.ambient_hud_syncs, 1);
        assert_eq!(rec.tray_refreshes, 1);
        assert_eq!(rec.changed_immediate, 1);
    }

    #[tokio::test]
    async fn normal_event_pump_throttles_streaming_transfers_and_coalesces_changed_debounce() {
        let (tx, rx) = broadcast::channel::<EngineEvent>(64);
        let xfer_id = Uuid::now_v7();
        let snapshot = LiveReconciliationSnapshot {
            local_device_id: DeviceId([0; 16]),
            otp_config: OtpConfig::default(),
            active_otps: Vec::new(),
            inactive_otp_ids: Vec::new(),
            hud_dismissed_otp_ids: HashSet::new(),
            pending_team_offers: Vec::new(),
            transfers: Vec::new(),
            spaces_state: SpacesState::default(),
            tray_attention: TrayAttentionSnapshot::default(),
        };
        let (sink, recorded, mut debounced_rx) =
            RecordingPumpSink::with_static_snapshot_and_watch(snapshot);
        let shutting_down = Arc::new(AtomicBool::new(false));

        // Buffer all events before spawning so the pump drains the entire burst immediately
        // inside a single debounce window with zero producer/consumer race.
        let _ = tx.send(EngineEvent::FileTransferUpdated(sample_transfer(
            xfer_id,
            TransferStatus::Transferring,
            1_000,
            0,
        )));
        let _ = tx.send(EngineEvent::FileTransferUpdated(sample_transfer(
            xfer_id,
            TransferStatus::Transferring,
            2_000,
            0,
        )));
        let _ = tx.send(EngineEvent::FileTransferUpdated(sample_transfer(
            xfer_id,
            TransferStatus::Transferring,
            3_000,
            0,
        )));
        // Terminal status transition emits immediately AND triggers a tray refresh.
        let _ = tx.send(EngineEvent::FileTransferUpdated(sample_transfer(
            xfer_id,
            TransferStatus::Completed,
            10_000,
            2,
        )));
        // Nearby pairing & peer updates coalesce into one debounced `unisync://changed`.
        let _ = tx.send(EngineEvent::NearbyPairingChanged);
        let _ = tx.send(EngineEvent::ClipboardDownloadPolicyChanged);

        let pump = tokio::spawn(run_engine_event_pump(
            rx,
            Arc::clone(&shutting_down),
            Duration::from_millis(80),
            Duration::from_secs(10),
            sink,
        ));

        // Deterministic synchronization: wait until the coalesced debounced refresh actually fires
        // instead of racing a tight wall-clock sleep against task scheduling under load.
        tokio::time::timeout(Duration::from_secs(5), debounced_rx.wait_for(|&n| n >= 1))
            .await
            .expect("debounced unisync://changed must fire within timeout")
            .expect("debounced watch sender remained alive");

        shutting_down.store(true, Ordering::Release);
        drop(tx);
        pump.await.expect("pump exited cleanly");

        let rec = lock_unpoisoned(&recorded);
        assert_eq!(
            rec.transfers,
            vec![
                (xfer_id, TransferStatus::Transferring, 1_000),
                (xfer_id, TransferStatus::Completed, 10_000),
            ]
        );
        // Tray refreshed on entering Transferring, on Completed, and on NearbyPairingChanged.
        assert_eq!(rec.tray_refreshes, 3);
        assert_eq!(rec.changed_debounced, 1);
    }

    #[test]
    fn consent_between_two_replayed_offers_revokes_the_second_notification() {
        let batch = TeamOfferBatch::default();
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        batch.begin([a, b]);
        let mut sent = Vec::new();
        assert!(batch.emit(a, || sent.push(a)));
        let response = batch.responding(b);
        assert!(!batch.emit(b, || sent.push(b)));
        batch.begin([b]);
        drop(response);
        assert!(!batch.emit(b, || sent.push(b)));
        assert_eq!(sent, [a]);
    }

    #[tokio::test]
    async fn sender_cancellation_during_replay_skips_only_the_cancelled_dispatch() {
        use unisync_core::{TeamDispatchDirection, TeamDispatchRow, TeamDispatchStatus};

        let (_dir, engine) = test_engine("Replay cancellation", PlatformKind::Windows).await;
        let circle = engine
            .create_team_circle(CreateTeamCircleParams {
                name: "Replay".into(),
                ..Default::default()
            })
            .unwrap();
        let offers = ["First", "Cancelled", "Last"].map(|name| {
            let mut offer = sample_team_offer(Uuid::now_v7(), name);
            offer.team_circle_id = circle.team_circle_id;
            offer.expires_at_ms = None;
            engine
                .storage()
                .insert_team_dispatch(&TeamDispatchRow {
                    dispatch_id: offer.dispatch_id,
                    batch_id: None,
                    team_circle_id: offer.team_circle_id,
                    direction: TeamDispatchDirection::Incoming,
                    sender_user_id: offer.sender_user_id,
                    sender_user_name: offer.sender_display_name.clone(),
                    sender_device_id: offer.sender_device_id,
                    sender_device_name: offer.sender_device_name.clone(),
                    recipient_user_id: UserId([5; 16]),
                    recipient_user_name: "Recipient".into(),
                    recipient_device_id: engine.device_id(),
                    recipient_device_name: "Desktop".into(),
                    status: TeamDispatchStatus::AwaitingConsent,
                    note: None,
                    total_items: 1,
                    accepted_items: 0,
                    total_bytes: offer.total_bytes,
                    transferred_bytes: 0,
                    aggregate_blake3: None,
                    error_reason: None,
                    expires_at_ms: None,
                    created_at_ms: 1_000,
                    updated_at_ms: 1_000,
                })
                .unwrap();
            offer
        });
        let [first, cancelled, last] = offers.each_ref().map(|offer| offer.dispatch_id);
        let mut sent = Vec::new();
        TeamOfferBatch::default().replay(
            vec![first.0, cancelled.0, last.0],
            || offers.to_vec(),
            |offer| team_offer_awaits_consent(&engine, offer),
            |offer| {
                sent.push(offer.dispatch_id);
                if offer.dispatch_id == first {
                    assert!(engine
                        .storage()
                        .update_team_dispatch_status(
                            cancelled,
                            TeamDispatchStatus::Cancelled,
                            None,
                            2_000,
                        )
                        .unwrap());
                }
            },
        );
        assert_eq!(sent, [first, last]);
        engine.shutdown();
    }

    #[test]
    fn replay_lookup_error_rechecks_live_queue_for_pending_and_cancelled_offers() {
        let first = sample_team_offer(Uuid::now_v7(), "First");
        let pending = sample_team_offer(Uuid::now_v7(), "Pending");
        let cancelled = sample_team_offer(Uuid::now_v7(), "Cancelled");
        let mut reads = 0;
        let mut sent = Vec::new();
        TeamOfferBatch::default().replay(
            vec![
                first.dispatch_id.0,
                pending.dispatch_id.0,
                cancelled.dispatch_id.0,
            ],
            || {
                reads += 1;
                if reads == 1 {
                    vec![first.clone(), pending.clone(), cancelled.clone()]
                } else {
                    vec![pending.clone()]
                }
            },
            |offer| (offer.dispatch_id == first.dispatch_id).then_some(true),
            |offer| sent.push(offer.dispatch_id),
        );
        assert_eq!(sent, [first.dispatch_id, pending.dispatch_id]);
        assert_eq!(reads, 3);
    }

    #[tokio::test]
    async fn resolved_broadcasts_cannot_evict_a_pending_notification() {
        let pending = sample_team_offer(Uuid::now_v7(), "Pending");
        let snapshot = LiveReconciliationSnapshot {
            local_device_id: DeviceId([0; 16]),
            otp_config: OtpConfig::default(),
            active_otps: Vec::new(),
            inactive_otp_ids: Vec::new(),
            hud_dismissed_otp_ids: HashSet::new(),
            pending_team_offers: vec![pending.clone()],
            transfers: Vec::new(),
            spaces_state: SpacesState::default(),
            tray_attention: TrayAttentionSnapshot::default(),
        };
        let (sink, recorded) = RecordingPumpSink::with_static_snapshot(snapshot.clone());
        let mut tracker = EventPumpTracker::new();
        assert!(deliver_live_team_offer(
            &mut tracker,
            &sink,
            pending.dispatch_id.0
        ));
        for _ in 0..MAX_DELIVERED_DEDUP_IDS {
            assert!(!deliver_live_team_offer(
                &mut tracker,
                &sink,
                Uuid::now_v7()
            ));
        }
        assert_eq!(tracker.live_team_arrivals_since_snapshot, 1);
        apply_lag_reconciliation(tracker.reconcile_from_snapshot(1, snapshot), &sink).await;
        assert_eq!(
            lock_unpoisoned(&recorded).team_offers,
            [pending.dispatch_id.0]
        );
    }

    #[tokio::test]
    async fn lag_replay_skips_offers_declined_after_capture_and_leaves_new_arrivals_live() {
        let declined = sample_team_offer(Uuid::now_v7(), "Declined");
        let pending = sample_team_offer(Uuid::now_v7(), "Still pending");
        let newer = sample_team_offer(Uuid::now_v7(), "New");
        let mut snapshot = LiveReconciliationSnapshot {
            local_device_id: DeviceId([0; 16]),
            otp_config: OtpConfig::default(),
            active_otps: Vec::new(),
            inactive_otp_ids: Vec::new(),
            hud_dismissed_otp_ids: HashSet::new(),
            pending_team_offers: vec![declined.clone(), pending.clone()],
            transfers: Vec::new(),
            spaces_state: SpacesState::default(),
            tray_attention: TrayAttentionSnapshot::default(),
        };
        let mut tracker = EventPumpTracker::new();
        let plan = tracker.reconcile_from_snapshot(1, snapshot.clone());
        assert_eq!(plan.newly_arrived_team_offers.len(), 2);
        snapshot.pending_team_offers = vec![newer.clone(), pending.clone()];
        let (sink, recorded) = RecordingPumpSink::with_static_snapshot(snapshot);
        apply_lag_reconciliation(plan, &sink).await;
        assert_eq!(
            lock_unpoisoned(&recorded).team_offers,
            [pending.dispatch_id.0]
        );
        assert!(!tracker.note_team_offer_arrived(declined.dispatch_id.0));
        assert!(!tracker.note_team_offer_arrived(pending.dispatch_id.0));
        assert!(tracker.note_team_offer_arrived(newer.dispatch_id.0));
    }

    #[tokio::test]
    async fn second_lag_does_not_revive_a_resolved_buffered_team_offer() {
        let (tx, rx) = broadcast::channel(2);
        let resolved = sample_team_offer(Uuid::now_v7(), "Resolved");
        let fresh = sample_team_offer(Uuid::now_v7(), "New");
        let (sink, recorded) =
            RecordingPumpSink::with_static_snapshot(LiveReconciliationSnapshot {
                local_device_id: DeviceId([0; 16]),
                otp_config: OtpConfig::default(),
                active_otps: Vec::new(),
                inactive_otp_ids: Vec::new(),
                hud_dismissed_otp_ids: HashSet::new(),
                pending_team_offers: vec![resolved.clone()],
                transfers: Vec::new(),
                spaces_state: SpacesState::default(),
                tray_attention: TrayAttentionSnapshot::default(),
            });
        let snapshot = Arc::clone(&sink.next_snapshot);
        let pump = run_engine_event_pump(
            rx,
            Arc::new(AtomicBool::new(false)),
            Duration::from_millis(10),
            Duration::from_millis(120),
            sink,
        );
        tokio::pin!(pump);
        for round in 0..2 {
            for _ in 0..3 {
                tx.send(EngineEvent::PeerDiscoveryChanged).unwrap();
            }
            if round == 1 {
                lock_unpoisoned(&snapshot)
                    .as_mut()
                    .unwrap()
                    .pending_team_offers
                    .clear();
                tx.send(EngineEvent::TeamOfferArrived(resolved.clone()))
                    .unwrap();
            }
            // Drive the pump until the empty channel yields Pending. The static
            // snapshot is immediately ready, so no timer or sleep is needed.
            tokio::select! {
                biased;
                _ = &mut pump => panic!("pump exited with sender open"),
                _ = std::future::ready(()) => {}
            }
            assert_eq!(lock_unpoisoned(&recorded).presence_lags.len(), round + 1);
        }
        // The producer can broadcast a resolved offer *after* the second
        // snapshot if its network ACK was still pending during both lags.
        lock_unpoisoned(&snapshot)
            .as_mut()
            .unwrap()
            .pending_team_offers
            .push(fresh.clone());
        tx.send(EngineEvent::TeamOfferArrived(resolved.clone()))
            .unwrap();
        tx.send(EngineEvent::TeamOfferArrived(fresh.clone()))
            .unwrap();
        drop(tx);
        pump.await;
        assert_eq!(
            lock_unpoisoned(&recorded).team_offers,
            vec![resolved.dispatch_id.0, fresh.dispatch_id.0]
        );
    }

    #[tokio::test]
    async fn buffered_after_lag_otp_and_team_offer_are_deduplicated_and_emitted_once() {
        // Capacity 4: send 10 dummy events to force overflow, followed by an OTP and a Team offer
        // that REMAIN buffered in the ring buffer right behind the lag gap.
        let (tx, rx) = broadcast::channel::<EngineEvent>(4);
        let otp_id = Uuid::now_v7();
        let offer_id = Uuid::now_v7();
        let otp_rec = sample_otp_record_at(otp_id, "482910", 5_000, 1);
        let offer = sample_team_offer(offer_id, "Core Eng");

        for _ in 0..10 {
            let _ = tx.send(EngineEvent::PeerDiscoveryChanged);
        }
        let _ = tx.send(EngineEvent::OtpReceived {
            record: otp_rec.clone(),
            origin_device_name: "Pixel 9".into(),
        });
        let _ = tx.send(EngineEvent::TeamOfferArrived(offer.clone()));
        drop(tx);

        // Live snapshot already holds BOTH arrivals when `RecvError::Lagged` runs.
        let snapshot = LiveReconciliationSnapshot {
            local_device_id: DeviceId([0; 16]),
            otp_config: OtpConfig::default(),
            active_otps: vec![(otp_rec, "Pixel 9".into())],
            inactive_otp_ids: Vec::new(),
            hud_dismissed_otp_ids: HashSet::new(),
            pending_team_offers: vec![offer],
            transfers: Vec::new(),
            spaces_state: SpacesState::default(),
            tray_attention: TrayAttentionSnapshot {
                incoming_pairing_from: None,
                active_otp_count: 1,
                pending_team_offers: 1,
                pending_team_joins: 0,
                active_transfers: 0,
            },
        };
        let (sink, recorded) = RecordingPumpSink::with_static_snapshot(snapshot);

        run_engine_event_pump(
            rx,
            Arc::new(AtomicBool::new(false)),
            Duration::from_millis(10),
            Duration::from_millis(120),
            sink,
        )
        .await;

        let rec = lock_unpoisoned(&recorded);
        assert_eq!(rec.presence_lags, vec![8]);
        assert_eq!(
            rec.otp_arrivals,
            vec![(otp_id, "Pixel 9".to_string())],
            "buffered OtpReceived after lag reconciliation must NEVER double-deliver"
        );
        assert_eq!(
            rec.team_offers,
            vec![offer_id],
            "buffered TeamOfferArrived after lag reconciliation must NEVER double-deliver"
        );
    }

    #[tokio::test]
    async fn lagged_multi_otp_replay_orders_oldest_to_newest_and_leaves_newest_on_clipboard() {
        let (tx, rx) = broadcast::channel::<EngineEvent>(2);
        let oldest_id = Uuid::now_v7();
        let middle_id = Uuid::now_v7();
        let newest_id = Uuid::now_v7();

        // Storage (`list_active_otps`) returns active OTPs newest-first.
        let newest = sample_otp_record_at(newest_id, "999999", 3_000, 1);
        let middle = sample_otp_record_at(middle_id, "555555", 2_000, 1);
        let oldest = sample_otp_record_at(oldest_id, "111111", 1_000, 1);

        let snapshot = LiveReconciliationSnapshot {
            local_device_id: DeviceId([0; 16]),
            otp_config: OtpConfig::default(),
            active_otps: vec![
                (newest, "Phone".into()),
                (middle, "Phone".into()),
                (oldest, "Phone".into()),
            ],
            inactive_otp_ids: Vec::new(),
            hud_dismissed_otp_ids: HashSet::new(),
            pending_team_offers: Vec::new(),
            transfers: Vec::new(),
            spaces_state: SpacesState::default(),
            tray_attention: TrayAttentionSnapshot {
                incoming_pairing_from: None,
                active_otp_count: 3,
                pending_team_offers: 0,
                pending_team_joins: 0,
                active_transfers: 0,
            },
        };
        let (sink, recorded) = RecordingPumpSink::with_static_snapshot(snapshot);

        for _ in 0..8 {
            let _ = tx.send(EngineEvent::PeerDiscoveryChanged);
        }
        drop(tx);

        run_engine_event_pump(
            rx,
            Arc::new(AtomicBool::new(false)),
            Duration::from_millis(10),
            Duration::from_millis(120),
            sink,
        )
        .await;

        {
            let rec = lock_unpoisoned(&recorded);
            assert_eq!(
                rec.otp_arrival_details,
                vec![
                    (oldest_id, "111111".to_string(), false),
                    (middle_id, "555555".to_string(), false),
                    (newest_id, "999999".to_string(), true),
                ],
                "lagged OTP replay must run oldest -> newest with auto-copy only on the newest code"
            );
            assert_eq!(
                rec.simulated_clipboard_code.as_deref(),
                Some("999999"),
                "newest OTP code must win on the clipboard after broadcast lag"
            );
        }

        // Also verify equal-timestamp tie-breaking preserves reverse-of-storage (oldest -> newest).
        let mut tracker = EventPumpTracker::new();
        let tie_newest_id = Uuid::now_v7();
        let tie_oldest_id = Uuid::now_v7();
        let tie_snap = LiveReconciliationSnapshot {
            local_device_id: DeviceId([0; 16]),
            otp_config: OtpConfig::default(),
            active_otps: vec![
                (sample_otp_record(tie_newest_id, "888888"), "iPhone".into()),
                (sample_otp_record(tie_oldest_id, "222222"), "iPhone".into()),
            ],
            inactive_otp_ids: Vec::new(),
            hud_dismissed_otp_ids: HashSet::new(),
            pending_team_offers: Vec::new(),
            transfers: Vec::new(),
            spaces_state: SpacesState::default(),
            tray_attention: TrayAttentionSnapshot::default(),
        };
        let tie_plan = tracker.reconcile_from_snapshot(3, tie_snap);
        let tie_ids: Vec<Uuid> = tie_plan
            .newly_arrived_otps
            .iter()
            .map(|(r, _)| r.id)
            .collect();
        assert_eq!(tie_ids, vec![tie_oldest_id, tie_newest_id]);

        // Verify a HUD-dismissed newest OTP is skipped during lag replay (does NOT steal the
        // sole `allow_auto_copy = true` slot) so the next-newest eligible OTP wins on clipboard,
        // while keeping the dismissed OTP in expiry tracking if it disappears on a later lag.
        let dismissed_newest_id = Uuid::now_v7();
        let next_newest_id = Uuid::now_v7();
        let older_id = Uuid::now_v7();
        let mut dismissed_tracker = EventPumpTracker::new();
        assert_eq!(
            dismissed_tracker.note_otp_received(&sample_otp_record_at(
                dismissed_newest_id,
                "777777",
                4_000,
                1
            )),
            Some(true)
        );
        let mut hud_dismissed = HashSet::new();
        hud_dismissed.insert(dismissed_newest_id);

        let snap_with_dismissed = LiveReconciliationSnapshot {
            local_device_id: DeviceId([0; 16]),
            otp_config: OtpConfig::default(),
            active_otps: vec![
                (
                    sample_otp_record_at(dismissed_newest_id, "777777", 4_000, 1),
                    "Phone".into(),
                ),
                (
                    sample_otp_record_at(next_newest_id, "666666", 3_000, 1),
                    "Phone".into(),
                ),
                (
                    sample_otp_record_at(older_id, "555555", 2_000, 1),
                    "Phone".into(),
                ),
            ],
            inactive_otp_ids: Vec::new(),
            hud_dismissed_otp_ids: hud_dismissed,
            pending_team_offers: Vec::new(),
            transfers: Vec::new(),
            spaces_state: SpacesState::default(),
            tray_attention: TrayAttentionSnapshot::default(),
        };
        let plan_with_dismissed =
            dismissed_tracker.reconcile_from_snapshot(5, snap_with_dismissed.clone());
        let (dismissed_sink, dismissed_recorded) =
            RecordingPumpSink::with_static_snapshot(snap_with_dismissed);
        apply_lag_reconciliation(plan_with_dismissed, &dismissed_sink).await;

        {
            let dr = lock_unpoisoned(&dismissed_recorded);
            assert_eq!(
                dr.otp_arrival_details,
                vec![
                    (older_id, "555555".to_string(), false),
                    (next_newest_id, "666666".to_string(), true),
                ],
                "HUD-dismissed newest OTP must not replay or steal allow_auto_copy from next-newest eligible OTP"
            );
            assert_eq!(
                dr.simulated_clipboard_code.as_deref(),
                Some("666666"),
                "next-newest eligible OTP must win on the clipboard when newest was HUD-dismissed"
            );
        }

        // Subsequent lag after `dismissed_newest_id` expires must still emit expiry for it.
        let snap_after_dismissed_expired = LiveReconciliationSnapshot {
            local_device_id: DeviceId([0; 16]),
            otp_config: OtpConfig::default(),
            active_otps: vec![
                (
                    sample_otp_record_at(next_newest_id, "666666", 3_000, 1),
                    "Phone".into(),
                ),
                (
                    sample_otp_record_at(older_id, "555555", 2_000, 1),
                    "Phone".into(),
                ),
            ],
            inactive_otp_ids: vec![dismissed_newest_id],
            hud_dismissed_otp_ids: HashSet::new(),
            pending_team_offers: Vec::new(),
            transfers: Vec::new(),
            spaces_state: SpacesState::default(),
            tray_attention: TrayAttentionSnapshot::default(),
        };
        let expiry_plan =
            dismissed_tracker.reconcile_from_snapshot(2, snap_after_dismissed_expired);
        assert_eq!(
            expiry_plan.expired_otp_ids,
            vec![dismissed_newest_id],
            "HUD-dismissed OTP must remain tracked for expiry reconciliation"
        );
    }

    #[tokio::test]
    async fn local_otp_capture_with_paste_stack_disarmed_refreshes_ambient_hud_and_tray() {
        let (_dir, engine) = test_engine("Local-OTP-Pump-QA", PlatformKind::Windows).await;
        let rx = engine.subscribe();
        let (sink, recorded) = RecordingPumpSink::with_live_engine(
            Arc::clone(&engine),
            Arc::new(Mutex::new(Vec::new())),
        );
        let shutting_down = Arc::new(AtomicBool::new(false));
        let pump = tokio::spawn(run_engine_event_pump(
            rx,
            Arc::clone(&shutting_down),
            Duration::from_millis(20),
            Duration::from_millis(120),
            sink,
        ));

        // 1. Capture a real local non-OTP clip first (Paste Stack disarmed): must NOT trigger
        //    spurious Ambient HUD or tray refreshes.
        let plain_id = Uuid::now_v7();
        let (manual_tx, manual_rx) = broadcast::channel::<EngineEvent>(16);
        let (plain_sink, plain_recorded) = RecordingPumpSink::with_static_snapshot(
            LiveReconciliationSnapshot {
                local_device_id: DeviceId([0; 16]),
                otp_config: OtpConfig::default(),
                active_otps: Vec::new(),
                inactive_otp_ids: Vec::new(),
            hud_dismissed_otp_ids: HashSet::new(),
                pending_team_offers: Vec::new(),
                transfers: Vec::new(),
                spaces_state: SpacesState::default(),
                tray_attention: TrayAttentionSnapshot::default(),
            },
        );
        let _ = manual_tx.send(EngineEvent::LocalPasteCaptured(sample_plain_text_record(
            plain_id,
            "regular clipboard note",
        )));
        drop(manual_tx);
        run_engine_event_pump(
            manual_rx,
            Arc::new(AtomicBool::new(false)),
            Duration::from_millis(10),
            Duration::from_millis(120),
            plain_sink,
        )
        .await;
        {
            let pr = lock_unpoisoned(&plain_recorded);
            assert_eq!(pr.local_captures, vec![plain_id]);
            assert_eq!(pr.ambient_hud_syncs, 0);
            assert_eq!(pr.tray_refreshes, 0);
        }

        // 2. Capture a real local Messages/WinRT OTP through `engine.capture_otp`, which emits
        //    `EngineEvent::LocalPasteCaptured` while Paste Stack is disarmed -> MUST refresh
        //    both Ambient HUD and tray attention/badge!
        let captured = engine
            .capture_otp(OtpCaptureInput {
                raw_text: "Your Linear verification code is 640182".into(),
                title: Some("Linear".into()),
                sender: Some("Linear".into()),
                app_id: Some("com.apple.MobileSMS".into()),
                app_name: Some("Messages".into()),
                channel: OtpChannel::Sms,
                received_at_ms: 0,
            })
            .await
            .expect("capture local otp")
            .expect("otp record created");

        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let done = {
                    let rec = lock_unpoisoned(&recorded);
                    rec.local_captures.contains(&captured.id)
                        && rec.ambient_hud_syncs >= 1
                        && rec.tray_refreshes >= 1
                };
                if done {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("local OTP capture must trigger Ambient HUD sync and tray refresh with Paste Stack disarmed");

        {
            let rec = lock_unpoisoned(&recorded);
            assert!(rec.local_captures.contains(&captured.id));
            assert!(rec.ambient_hud_syncs >= 1);
            assert!(rec.tray_refreshes >= 1);
        }

        shutting_down.store(true, Ordering::Release);
        engine.shutdown();
        let _ = tokio::time::timeout(Duration::from_secs(3), pump).await;
    }

    #[test]
    fn tracked_clipboard_otps_exposes_tracked_ids_and_clears_on_take() {
        let mut tracked = crate::otp_bridge::TrackedClipboardOtps::default();
        let id1 = Uuid::now_v7();
        let id2 = Uuid::now_v7();
        tracked.track(id1, "123 456", "123456");
        tracked.track(id2, "999888", "999888");

        let ids = tracked.tracked_ids();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&id1));
        assert!(ids.contains(&id2));

        let taken = tracked.take(id1);
        assert_eq!(taken, vec!["123 456".to_string(), "123456".to_string()]);
        assert_eq!(tracked.tracked_ids(), vec![id2]);
    }

    #[cfg(windows)]
    #[test]
    fn windows_power_throttling_opt_out_wired_into_desktop_is_non_fatal() {
        let report = crate::disable_process_power_throttling();
        assert!(!report.detail.is_empty());
        assert!(!report.status.as_str().is_empty());
    }

    #[test]
    fn changed_dispatch_coalescer_coalesces_escalates_and_preserves_immediate_on_error() {
        let coalescer = ChangedDispatchCoalescer::new();

        // First debounced request schedules main-thread closure; duplicates coalesce.
        assert!(coalescer.request(false));
        assert!(!coalescer.request(false));
        assert!(!coalescer.take_on_main_thread());

        // Subsequent debounced request re-arms cleanly, and immediate escalates without duplicating.
        assert!(coalescer.request(false));
        assert!(!coalescer.request(true));
        assert!(!coalescer.request(false));
        assert!(coalescer.take_on_main_thread());

        // Dispatch failure clears only queued bit while preserving immediate escalation for retry.
        assert!(coalescer.request(true));
        coalescer.clear_queued_on_dispatch_error();
        assert!(coalescer.request(false));
        assert!(coalescer.take_on_main_thread());

        // Idle take returns false.
        assert!(!coalescer.take_on_main_thread());
    }

    #[test]
    fn tray_attention_formats_nearby_pairing_and_team_join_requests_during_lag() {
        let snapshot = TrayAttentionSnapshot {
            incoming_pairing_from: Some("Prabesh iPhone".into()),
            active_otp_count: 0,
            pending_team_offers: 1,
            pending_team_joins: 2,
            active_transfers: 1,
        };
        assert_eq!(snapshot.attention_badge_count(), 5);
        assert_eq!(macos_tray_badge_title(&snapshot).as_deref(), Some(" 5"));
        let (label, tooltip) = format_tray_with_attention(
            "Connected · 1 peer online".into(),
            "UniSync — 1 peer online".into(),
            &snapshot,
        );
        assert_eq!(
            label,
            "Pairing request from Prabesh iPhone · 1 team offer · 2 join requests · 1 transfer"
        );
        assert_eq!(
            tooltip,
            "UniSync — Pairing request from Prabesh iPhone · 1 team offer · 2 join requests · 1 transfer"
        );
    }

    #[tokio::test]
    async fn older_unseen_otp_in_reconcile_never_overwrites_already_delivered_newer_otp() {
        // H1 regression: deliver newer OTP B live -> reconcile snapshot [B, A (older unseen)]
        // -> A must be surfaced with allow_auto_copy=false so clipboard stays on newer code B.
        let (tx, rx) = broadcast::channel::<EngineEvent>(4);
        let newer_b_id = Uuid::now_v7();
        let older_a_id = Uuid::now_v7();
        let older_live_c_id = Uuid::now_v7();

        let newer_b = sample_otp_record_at(newer_b_id, "999000", 5_000, 1);
        let older_a = sample_otp_record_at(older_a_id, "111000", 2_000, 1);
        let older_live_c = sample_otp_record_at(older_live_c_id, "100000", 1_000, 1);

        // Storage returns active OTPs newest-first: [B (newer), A (older unseen)].
        let snapshot = LiveReconciliationSnapshot {
            local_device_id: DeviceId([0; 16]),
            otp_config: OtpConfig::default(),
            active_otps: vec![
                (newer_b.clone(), "Phone".into()),
                (older_a.clone(), "Phone".into()),
            ],
            inactive_otp_ids: Vec::new(),
            hud_dismissed_otp_ids: HashSet::new(),
            pending_team_offers: Vec::new(),
            transfers: Vec::new(),
            spaces_state: SpacesState::default(),
            tray_attention: TrayAttentionSnapshot {
                incoming_pairing_from: None,
                active_otp_count: 2,
                pending_team_offers: 0,
                pending_team_joins: 0,
                active_transfers: 0,
            },
        };
        let (sink, recorded) = RecordingPumpSink::with_static_snapshot(snapshot);
        let shutting_down = Arc::new(AtomicBool::new(false));
        let pump = tokio::spawn(run_engine_event_pump(
            rx,
            Arc::clone(&shutting_down),
            Duration::from_millis(10),
            Duration::from_millis(120),
            sink,
        ));

        // 1. Deliver newer OTP B live -> auto-copied to clipboard.
        let _ = tx.send(EngineEvent::OtpReceived {
            record: newer_b.clone(),
            origin_device_name: "Phone".into(),
        });
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if !lock_unpoisoned(&recorded).otp_arrival_details.is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("newer OTP B delivered live");

        // 2. Overflow channel so pump hits `Lagged` and reconciles [B (newer), A (older unseen)].
        for _ in 0..12 {
            let _ = tx.send(EngineEvent::PeerDiscoveryChanged);
        }
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if lock_unpoisoned(&recorded).otp_arrival_details.len() >= 2 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("older unseen OTP A surfaced during lag reconciliation");

        // 3. Also verify out-of-order live OtpReceived for an even older OTP C does NOT auto-copy.
        let _ = tx.send(EngineEvent::OtpReceived {
            record: older_live_c,
            origin_device_name: "Phone".into(),
        });
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if lock_unpoisoned(&recorded).otp_arrival_details.len() >= 3 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("older live OTP C surfaced");

        shutting_down.store(true, Ordering::Release);
        drop(tx);
        pump.await.expect("pump exited cleanly");

        {
            let rec = lock_unpoisoned(&recorded);
            assert_eq!(
                rec.otp_arrival_details,
                vec![
                    (newer_b_id, "999000".to_string(), true),
                    (older_a_id, "111000".to_string(), false),
                    (older_live_c_id, "100000".to_string(), false),
                ],
                "older OTPs must NEVER receive allow_auto_copy after a newer live OTP was delivered"
            );
            assert_eq!(
                rec.simulated_clipboard_code.as_deref(),
                Some("999000"),
                "newer OTP B must remain on the clipboard untouched"
            );
        }

        // 4. Positive control: delivering older OTP A first, then reconciling [D (newer unseen), A]
        //    MUST still grant allow_auto_copy to newer OTP D; and a single unseen OTP still auto-copies.
        let mut tracker = EventPumpTracker::new();
        let older_first = sample_otp_record_at(Uuid::now_v7(), "222222", 1_000, 1);
        let newer_second = sample_otp_record_at(Uuid::now_v7(), "888888", 9_000, 1);
        assert_eq!(tracker.note_otp_received(&older_first), Some(true));

        let snap_newer = LiveReconciliationSnapshot {
            local_device_id: DeviceId([0; 16]),
            otp_config: OtpConfig::default(),
            active_otps: vec![
                (newer_second.clone(), "Phone".into()),
                (older_first, "Phone".into()),
            ],
            inactive_otp_ids: Vec::new(),
            hud_dismissed_otp_ids: HashSet::new(),
            pending_team_offers: Vec::new(),
            transfers: Vec::new(),
            spaces_state: SpacesState::default(),
            tray_attention: TrayAttentionSnapshot::default(),
        };
        let plan_newer = tracker.reconcile_from_snapshot(4, snap_newer.clone());
        assert_eq!(plan_newer.auto_copy_otp_id, Some(newer_second.id));
        let (sink_newer, rec_newer) = RecordingPumpSink::with_static_snapshot(snap_newer);
        apply_lag_reconciliation(plan_newer, &sink_newer).await;
        let rn = lock_unpoisoned(&rec_newer);
        assert_eq!(
            rn.otp_arrival_details,
            vec![(newer_second.id, "888888".to_string(), true)]
        );
        assert_eq!(rn.simulated_clipboard_code.as_deref(), Some("888888"));

        // Single unseen OTP on fresh tracker still auto-copies.
        let mut fresh_tracker = EventPumpTracker::new();
        let single_otp = sample_otp_record_at(Uuid::now_v7(), "424242", 3_000, 1);
        let snap_single = LiveReconciliationSnapshot {
            local_device_id: DeviceId([0; 16]),
            otp_config: OtpConfig::default(),
            active_otps: vec![(single_otp.clone(), "Phone".into())],
            inactive_otp_ids: Vec::new(),
            hud_dismissed_otp_ids: HashSet::new(),
            pending_team_offers: Vec::new(),
            transfers: Vec::new(),
            spaces_state: SpacesState::default(),
            tray_attention: TrayAttentionSnapshot::default(),
        };
        let plan_single = fresh_tracker.reconcile_from_snapshot(1, snap_single);
        assert_eq!(plan_single.auto_copy_otp_id, Some(single_otp.id));
    }

    #[tokio::test]
    async fn event_pump_dedup_handles_large_lag_overlap_above_512_and_stays_bounded_without_lag() {
        // M1 Part A: >512 buffered OTP and Team offer events sitting in the broadcast ring buffer
        // right behind a lag gap must NEVER double-deliver after lag reconciliation.
        const OVERLAP_COUNT: usize = 700;
        let (tx, rx) = broadcast::channel::<EngineEvent>(2048);

        let mut active_otps = Vec::with_capacity(OVERLAP_COUNT);
        let mut pending_offers = Vec::with_capacity(OVERLAP_COUNT);

        // Overflow the 2048-slot channel first so `rx.recv()` hits `RecvError::Lagged`, leaving
        // all 700 OTPs + 700 Team offers (1400 events < 2048) buffered directly behind the lag gap.
        for _ in 0..1000 {
            let _ = tx.send(EngineEvent::PeerDiscoveryChanged);
        }
        for i in 0..OVERLAP_COUNT {
            let otp = sample_otp_record_at(
                Uuid::now_v7(),
                &format!("{:06}", 100_000 + i),
                1_000 + i as u64,
                0,
            );
            let offer = sample_team_offer(Uuid::now_v7(), "Eng");
            let _ = tx.send(EngineEvent::OtpReceived {
                record: otp.clone(),
                origin_device_name: "Phone".into(),
            });
            let _ = tx.send(EngineEvent::TeamOfferArrived(offer.clone()));
            active_otps.push((otp, "Phone".into()));
            pending_offers.push(offer);
        }
        // These older offers are still pending but outside the buffered overlap.
        pending_offers.reverse();
        pending_offers.extend(
            (0..MAX_DELIVERED_DEDUP_IDS).map(|_| sample_team_offer(Uuid::now_v7(), "Older")),
        );
        let pending_count = pending_offers.len();
        active_otps.reverse();
        drop(tx);

        let snapshot = LiveReconciliationSnapshot {
            local_device_id: DeviceId([0; 16]),
            otp_config: OtpConfig::default(),
            active_otps,
            inactive_otp_ids: Vec::new(),
            hud_dismissed_otp_ids: HashSet::new(),
            pending_team_offers: pending_offers,
            transfers: Vec::new(),
            spaces_state: SpacesState::default(),
            tray_attention: TrayAttentionSnapshot::default(),
        };
        // Also exercise the inverse sequence: a full FIFO of normal events
        // followed by more normal events, then a lag. Future pending offers
        // must not be marked delivered until their event actually arrives.
        let mut live = EventPumpTracker::new();
        for offer in snapshot.pending_team_offers.iter().rev() {
            assert!(live.note_team_offer_arrived(offer.dispatch_id.0));
            if live.live_team_arrivals_since_snapshot >= MAX_DELIVERED_DEDUP_IDS {
                live.checkpoint_team_deliveries(&snapshot.pending_team_offers);
            }
        }
        assert!(live
            .reconcile_from_snapshot(1, snapshot.clone())
            .newly_arrived_team_offers
            .is_empty());

        let mut replay = EventPumpTracker::new();
        assert_eq!(
            replay
                .reconcile_from_snapshot(1, snapshot.clone())
                .newly_arrived_team_offers
                .len(),
            pending_count,
        );
        let mut next = snapshot.clone();
        let fresh = Uuid::now_v7();
        next.pending_team_offers
            .insert(0, sample_team_offer(fresh, "New"));
        let arrivals = replay
            .reconcile_from_snapshot(1, next)
            .newly_arrived_team_offers;
        assert_eq!(arrivals.len(), 1);
        assert_eq!(arrivals[0].dispatch_id.0, fresh);
        assert!(!replay.note_team_offer_arrived(fresh));

        let (sink, recorded) = RecordingPumpSink::with_static_snapshot(snapshot);

        run_engine_event_pump(
            rx,
            Arc::new(AtomicBool::new(false)),
            Duration::from_millis(10),
            Duration::from_millis(120),
            sink,
        )
        .await;

        let rec = lock_unpoisoned(&recorded);
        assert_eq!(rec.presence_lags.len(), 1);
        assert_eq!(
            rec.otp_arrivals.len(),
            OVERLAP_COUNT,
            ">512 buffered OTPs behind a lag gap must each deliver exactly once"
        );
        assert_eq!(
            rec.team_offers.len(),
            pending_count,
            ">512 buffered Team offers behind a lag gap must each deliver exactly once"
        );
        let unique_otps: HashSet<Uuid> = rec.otp_arrivals.iter().map(|(id, _)| *id).collect();
        let unique_offers: HashSet<Uuid> = rec.team_offers.iter().copied().collect();
        assert_eq!(unique_otps.len(), OVERLAP_COUNT);
        assert_eq!(unique_offers.len(), pending_count);

        // M1 Part B: Repeated Team offers well past MAX_DELIVERED_DEDUP_IDS without ANY lag must
        // stay strictly bounded in memory and still deduplicate recent repeated offer IDs.
        let mut tracker = EventPumpTracker::new();
        let total_offers = MAX_DELIVERED_DEDUP_IDS + 500;
        let mut recent_ids = Vec::new();
        for i in 0..total_offers {
            let id = Uuid::now_v7();
            assert!(
                tracker.note_team_offer_arrived(id),
                "first arrival of unique team offer must deliver"
            );
            assert!(
                !tracker.note_team_offer_arrived(id),
                "immediate duplicate team offer must be deduplicated"
            );
            if i + 100 >= total_offers {
                recent_ids.push(id);
            }
        }
        assert_eq!(
            tracker.delivered_team_offer_dedup_len(),
            MAX_DELIVERED_DEDUP_IDS,
            "team offer dedup tracking must stay strictly bounded without lag"
        );
        for id in recent_ids {
            assert!(
                !tracker.note_team_offer_arrived(id),
                "recent team offers within the bounded ring must remain deduplicated"
            );
        }
        assert_eq!(tracker.delivered_otp_dedup_len(), 0);
    }
}
