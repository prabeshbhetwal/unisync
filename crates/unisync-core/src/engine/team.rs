//! LAN Team Circle, SPAKE2/Nearby Joining, 6-Layer Sensitive Item Shield, Capability-Gated
//! Batch Dispatch, and Strictly Quarantined Team Inbox runtime (`CD-11`–`CD-19`).
//!
//! Security invariants:
//! - Active Team peer links are strictly keyed by `(peer_device_id, team_circle_id)`.
//! - `/unisync/team/*` connections ONLY decode/encode [`TeamWireMessage`] and NEVER touch
//!   Personal `paste_items`, `paste_fts`, `circle_state`, or Personal `BlobStore` blobs unless
//!   explicitly authorized by [`Storage::authorize_team_blob_pull`] for an accepted outgoing dispatch.
//! - Incoming Team items land strictly in `team_inbox_items` + `team_inbox_fts` + `<data_dir>/team-blobs`
//!   and NEVER enter Personal history until the user explicitly calls [`UniSyncEngine::promote_team_item`].

use super::team_mdns::{build_team_mdns_records, DiscoveredTeamRoom, TeamMdnsDiscovery, TeamMdnsEvent};
use super::*;
use crate::crypto::{hkdf_sha256_32, xchacha_open, xchacha_seal};
use crate::network::{
    read_team_wire_message, write_team_wire_message, QUIC_ERR_UNTRUSTED_TEAM_PEER,
};
use crate::team_circle::{
    open_user_identity_sync, seal_user_identity_sync, TeamCircleError, TeamCircleManager,
    TeamCircleRegistry, UserIdentityKeys,
};
use crate::team_join::{
    create_team_qr_invite, derive_visual_verification_motif, generate_team_room_code,
    parse_team_qr_invite_at, validate_nearby_join_request, TeamJoinError, TeamJoinHostSession,
    TeamJoinRateLimiter, TeamJoinerSession, VisualVerificationMotif,
};
use crate::team_shield::{
    screen_batch, BatchShieldReport, OcrStatus, ShieldContext, ShieldVerdict,
    DEFAULT_OVERRIDDEN_SECRET_TTL_MS,
};
use crate::team_storage::{
    NewTeamDispatch,
    PeerConsentOutcome, PendingTeamRemoval, StoredUserIdentity, TeamCircleStatus, TeamDispatchBatchRow, TeamDispatchDirection,
    TeamDispatchItemDecision, TeamDispatchItemRow, TeamDispatchRow, TeamDispatchStatus,
    TeamInboxItemRow, TeamStreamGrant,
};
use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::time::Duration;
use tokio::sync::{oneshot, RwLock as AsyncRwLock};
use tokio::time::timeout;
use unisync_protocol::{
    decode_team_payload, derive_team_monogram, encode_team_frame, validate_relative_path,
    validate_team_monogram, validate_team_name, BatchId, DeviceId, DispatchId, PasteRecord,
    PasteType, PlatformKind, SpaceId, TeamAutoAcceptPolicy, TeamCircleId, TeamCirclePolicy,
    TeamCircleSnapshot, TeamConsentDecision, TeamDeviceEntry, TeamEpoch, TeamItemPayload,
    TeamJoinMode, TeamJoinPolicy, TeamKeyGrant, TeamOfferItemSummary, TeamRole, TeamTtlMode,
    TeamUserProfile, TeamWireMessage, TransportTier, UserId, MAX_FRAME_SIZE,
    MAX_TEAM_DISPATCH_ITEMS, PROTOCOL_VERSION, STREAM_CHUNK_SIZE, TEAM_QR_URI_PREFIX,
};
use uuid::Uuid;
use zeroize::Zeroizing;

mod files;
#[cfg(test)]
mod tests;
use files::{
    free_space, has_room_for, inline_content_matches, matches_offered_size, payload_bytes, reserve_space,
    total_size, within_limits, CheckedDelivery,
};

const LOCAL_USER_SECRET_KV_KEY: &str = "team_user_identity_secret_v1";
const SOLO_TEAM_IDENTITY: &str = "team_solo_identity_v1";
const SEPARATION_PENDING: &str = "pending";
const LOCAL_USER_WRAP_INFO: &[u8] = b"unisync-local-user-key-wrap-v1";
const DEFAULT_TEAM_CREDENTIAL_TTL_SECS: u64 = 4 * 3600;
const EPHEMERAL_SESSION_TTL_MS: u64 = 4 * 3_600_000;
const TODAY_SESSION_TTL_MS: u64 = 12 * 3_600_000;
/// Wrong room codes a team accepts from the whole network before it changes the
/// code and pauses. Invitation links carry a long secret and keep working.
const TEAM_ROOM_CODE_MAX_FAILURES: usize = 10;
const TEAM_ROOM_CODE_WINDOW_MS: u64 = 10 * 60_000;
/// How early a code is replaced, so that a displayed code is always usable.
const TEAM_CREDENTIAL_RENEW_MS: u64 = 10_000;
const TEAM_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(8);
// Reserved only for a request on the Team channel before the host selects
// a circle. Never use this value for membership, signing or dispatch.
const HOST_CHOOSES: TeamCircleId = TeamCircleId([0; 16]);
const TEAM_NEARBY_APPROVAL_WINDOW: Duration = Duration::from_secs(60);
const TEAM_DISPATCH_CLOSED: u32 = 0x5444;
const TEAM_DISPATCH_EXPIRED: u32 = 0x5445;

enum InlineReply {
    Received,
    Expired,
    Incompatible,
}
const TEAM_COMPLETE_ACK_TIMEOUT: Duration = Duration::from_secs(60);
const TEAM_AUTO_ACCEPT_UNDER_10MB_BYTES: u64 = 10 * 1024 * 1024;
const TEAM_ASSIGNMENT_SLOTS: [u8; 6] = [0, 1, 2, 4, 5, 6];
/// Delivery receipts that return after a restart.
const TEAM_RECEIPT_HISTORY: u32 = 100;
const TEAM_RECEIPT_HISTORY_MS: u64 = 30 * 24 * 3_600_000;
/// Unanswered offers one device may keep open here. Further offers wait on the
/// sender's side.
const MAX_PENDING_OFFERS_PER_DEVICE: usize = 64;
const MAX_PENDING_OFFER_BYTES_PER_DEVICE: usize = 32 * 1024 * 1024;
const MAX_TEAM_THUMBNAIL_BYTES: usize = 32 * 1024;

// ── Public High-Level Engine DTO / View Types ───────────────────────────────────────────────────

/// Input parameters for [`UniSyncEngine::create_team_circle`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateTeamCircleParams {
    pub name: String,
    pub monogram: Option<String>,
    pub ttl_mode: TeamTtlMode,
    pub join_policy: TeamJoinPolicy,
    pub lan_only: bool,
    pub allow_mesh_vpn: bool,
    pub stealth_mdns: bool,
}

/// Settings a Host may change after creating a team. `None` keeps the value.
/// A CoHost may change `join_policy` only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TeamPolicyChange {
    pub name: Option<String>,
    pub join_policy: Option<TeamJoinPolicy>,
    pub lan_only: Option<bool>,
    pub allow_mesh_vpn: Option<bool>,
    pub allow_self_device_addition: Option<bool>,
    pub stealth_mdns: Option<bool>,
}

impl Default for CreateTeamCircleParams {
    fn default() -> Self {
        Self {
            name: "LAN Team".into(),
            monogram: None,
            ttl_mode: TeamTtlMode::EphemeralSession,
            join_policy: TeamJoinPolicy::CodeAndNearby,
            lan_only: true,
            allow_mesh_vpn: false,
            stealth_mdns: false,
        }
    }
}

/// Live view of a single device belonging to a Team Circle member.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TeamMemberDeviceView {
    pub device_id: DeviceId,
    pub device_name: String,
    pub platform: PlatformKind,
    pub online: bool,
    pub latency_ms: Option<f64>,
    pub color_slot: u8,
    pub is_self: bool,
}

/// Live view of a verified person inside a Team Circle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TeamMemberUserView {
    pub user_id: UserId,
    pub display_name: String,
    pub initials: String,
    pub fingerprint_short: String,
    pub avatar_seed: u32,
    pub role: TeamRole,
    pub color_slot: u8,
    pub is_self: bool,
    pub auto_accept_sender: bool,
    pub devices: Vec<TeamMemberDeviceView>,
}

/// Pending LAN-only Nearby Host Approval prompt (with 6-digit SAS + 4-tile motif).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamNearbyJoinPrompt {
    pub request_id: Uuid,
    pub peer_device_id: DeviceId,
    pub team_circle_id: TeamCircleId,
    pub user_id: UserId,
    pub display_name: String,
    pub device_name: String,
    pub platform: PlatformKind,
    pub verification_code: String,
    pub motif_seed: String,
    pub motif: VisualVerificationMotif,
    pub requested_at_ms: u64,
    pub incoming: bool,
}

/// Full live view of an active LAN Team Circle (feeds `TeamCircleDto` in Tauri IPC).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TeamCircleView {
    pub team_circle_id: TeamCircleId,
    pub name: String,
    pub monogram: String,
    pub local_role: TeamRole,
    pub ttl_mode: TeamTtlMode,
    pub expires_at_ms: Option<u64>,
    pub join_policy: TeamJoinPolicy,
    pub lan_only: bool,
    pub allow_mesh_vpn: bool,
    pub allow_self_device_addition: bool,
    pub stealth_mdns: bool,
    pub auto_accept_policy: TeamAutoAcceptPolicy,
    pub room_code: Option<String>,
    pub qr_uri: Option<String>,
    pub epoch: u64,
    pub status: TeamCircleStatus,
    pub members: Vec<TeamMemberUserView>,
    pub pending_join_requests: Vec<TeamNearbyJoinPrompt>,
    pub online_member_count: usize,
    pub online_device_count: usize,
    pub created_at_ms: u64,
}

/// Single recipient routing entry in a split-route [`TeamDispatchPlan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamDispatchRoute {
    pub recipient_user_id: UserId,
    pub recipient_device_ids: Vec<DeviceId>,
    pub item_ids: Vec<Uuid>,
    pub note: Option<String>,
    #[serde(default)]
    pub overridden_secret_item_ids: Vec<Uuid>,
}

/// Sender-local multi-recipient split-route dispatch plan (`10 + 6 + 2 = 18`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamDispatchPlan {
    pub team_circle_id: TeamCircleId,
    pub ttl_secs: u64,
    pub routes: Vec<TeamDispatchRoute>,
}

/// Per-recipient-device live receipt inside a [`TeamDispatchBatchReceipt`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamDispatchDeviceReceipt {
    pub dispatch_id: DispatchId,
    pub recipient_user_id: UserId,
    pub recipient_user_name: String,
    pub recipient_initials: String,
    pub recipient_device_id: DeviceId,
    pub recipient_device_name: String,
    pub recipient_platform: PlatformKind,
    pub item_count: u32,
    pub accepted_item_count: u32,
    pub total_bytes: u64,
    pub transferred_bytes: u64,
    pub status: TeamDispatchStatus,
    pub blake3_receipt: Option<String>,
    pub error: Option<String>,
    pub updated_at_ms: u64,
}

/// Live batch receipt matrix emitted via `EngineEvent::TeamReceiptUpdated`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamDispatchBatchReceipt {
    pub batch_id: BatchId,
    pub team_circle_id: TeamCircleId,
    pub team_circle_name: String,
    pub created_at_ms: u64,
    pub ttl_secs: u64,
    pub device_receipts: Vec<TeamDispatchDeviceReceipt>,
}

/// Lightweight manifest preview item inside [`TeamArrivalOfferSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamArrivalOfferItem {
    pub item_index: u32,
    pub team_item_id: Uuid,
    pub primary_type: PasteType,
    pub preview_text: String,
    pub file_name: Option<String>,
    pub total_size_bytes: u64,
    pub thumbnail_bytes: Option<Vec<u8>>,
    pub marked_sensitive: bool,
}

/// Incoming Team dispatch arrival awaiting recipient consent (emitted via `EngineEvent::TeamOfferArrived`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamArrivalOfferSnapshot {
    pub dispatch_id: DispatchId,
    pub team_circle_id: TeamCircleId,
    pub team_circle_name: String,
    pub team_circle_monogram: String,
    pub sender_user_id: UserId,
    pub sender_display_name: String,
    pub sender_initials: String,
    pub sender_device_id: DeviceId,
    pub sender_device_name: String,
    pub note: Option<String>,
    pub offered_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    pub total_bytes: u64,
    pub items: Vec<TeamArrivalOfferItem>,
    pub has_sensitive_items: bool,
}

/// Recipient consent action passed to [`UniSyncEngine::respond_team_offer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamOfferAction {
    AcceptAll,
    AcceptSubset,
    Decline,
}

/// Single quarantined item inside a [`TeamInboxBundle`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamInboxItemView {
    pub row: TeamInboxItemRow,
    pub team_circle_name: String,
    pub team_circle_monogram: String,
    pub note: Option<String>,
    pub blake3_receipt: Option<String>,
}

/// Grouped incoming Team Inbox delivery bundle (feeds `TeamInboxBundleDto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamInboxBundle {
    pub dispatch_id: DispatchId,
    pub team_circle_id: TeamCircleId,
    pub team_circle_name: String,
    pub team_circle_monogram: String,
    pub sender_user_id: UserId,
    pub sender_display_name: String,
    pub sender_initials: String,
    pub sender_device_name: String,
    pub received_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    pub note: Option<String>,
    pub items: Vec<TeamInboxItemView>,
    pub has_sensitive_items: bool,
    pub unread: bool,
}

// ── Internal Team Runtime State ─────────────────────────────────────────────────────────────────

#[derive(Clone)]
struct ActiveTeamJoinCredential {
    room_code: String,
    qr_secret: [u8; 16],
    qr_uri: String,
    expires_at_ms: u64,
}

#[derive(Clone)]
#[allow(dead_code)]
struct ActiveTeamPeerLink {
    conn: quinn::Connection,
    peer_id: DeviceId,
    team_circle_id: TeamCircleId,
    peer_ed25519: [u8; 32],
    remote_addr: SocketAddr,
    superseded: Arc<tokio::sync::Notify>,
    peer_boot_id: Uuid,
    latency_ms: Option<f64>,
}

impl ActiveTeamPeerLink {
    fn is_closed(&self) -> bool {
        self.conn.close_reason().is_some()
    }
}

type TeamPresence = HashMap<(DeviceId, TeamCircleId), Option<f64>>;

fn snapshot_team_presence(links: &HashMap<(DeviceId, TeamCircleId), ActiveTeamPeerLink>) -> TeamPresence {
    links.iter().filter(|(_, link)| !link.is_closed())
        .map(|(&key, link)| (key, link.latency_ms)).collect()
}

struct PendingTeamNearbyJoin {
    prompt: TeamNearbyJoinPrompt,
    response: Option<oneshot::Sender<Option<NearbyApproval>>>,
}

enum NearbyApproval {
    Existing(TeamCircleId, oneshot::Sender<TeamCircleId>),
    Create(Box<TeamCircleManager>, oneshot::Sender<TeamCircleId>),
}

// A reasonless cancellation is also sent by pre-recovery peers for a
// completed offer. Only use this explicit marker for a confirmed cancellation.
const TEAM_RECOVERY_CANCELLED: &str = "Recipient cancelled this delivery";
const TEAM_RECOVERY_EXPIRED: &str = "Recipient expired this delivery";
const TEAM_RECOVERY_REJECTED: &str = "Recipient rejected delivery recovery";

enum OfferReply {
    Ack,
    Replay,
    Recovery(Box<TeamWireMessage>),
    Reject,
}

struct PendingIncomingTeamOffer {
    snapshot: TeamArrivalOfferSnapshot,
    items: Vec<TeamOfferItemSummary>,
}

#[derive(Clone)]
struct PlannedBlobSlice {
    file_index: u32,
    blob_hash: [u8; 32],
    size_bytes: u64,
}

#[allow(dead_code)]
struct OutgoingDispatchState {
    batch_id: BatchId,
    team_circle_id: TeamCircleId,
    recipient_device_id: DeviceId,
    consent_tx: Option<oneshot::Sender<TeamConsentDecision>>,
    pending_decision: Option<TeamConsentDecision>,
    complete_tx: Option<oneshot::Sender<TeamCompleteAckResult>>,
    cancel_flag: Arc<AtomicBool>,
    cancel_notify: Arc<Notify>,
}

#[derive(Default)]
struct ApplyTeamEpochsOutcome {
    key_grant_rejected: bool,
    self_removed: bool,
    persistence_failed: bool,
}

struct TeamCompleteAckResult {
    verified_items: Vec<(u32, [u8; 32])>,
    aggregate_blake3: [u8; 32],
    ok: bool,
    error: Option<String>,
}

struct IncomingDispatchCollector {
    team_circle_id: TeamCircleId,
    team_name: String,
    sender_user_id: UserId,
    sender_user_name: String,
    sender_device_id: DeviceId,
    sender_device_name: String,
    expires_at_ms: Option<u64>,
    accepted_indices: HashSet<u32>,
    summaries: HashMap<u32, TeamOfferItemSummary>,
    payloads: HashMap<u32, TeamItemPayload>,
    expected_blobs: HashMap<ExpectedBlobKey, ExpectedBlobSpec>,
    received_blobs: HashSet<ExpectedBlobKey>,
    inline_received: bool,
    finalized: bool,
    /// Everything arrived after an automatic acceptance, but it looks
    /// sensitive. The user decides before anything is published.
    held_for_review: bool,
    /// The user decided about this content, not only about its preview.
    reviewed: bool,
    /// Items the user did not want when deciding about held content.
    left_out: HashSet<u32>,
}

impl PendingIncomingTeamOffer {
    fn preview_bytes(&self) -> usize {
        self.items.iter().map(|i| {
            i.title_preview.len() + i.thumbnail_bytes.as_ref().map_or(0, Vec::len)
                + i.file_names.iter().map(String::len).sum::<usize>()
        }).sum()
    }
}

impl IncomingDispatchCollector {
    // Validate the entire accepted subset before installing any part of the
    // manifest. A retransmission may reuse completed blobs only for an exact replay.
    fn receive_inline(&mut self, payloads: Vec<TeamItemPayload>) -> bool {
        if self.finalized || payloads.len() != self.accepted_indices.len() {
            return false;
        }
        let sizes: Vec<_> = payloads.iter().map(|p| {
            (payload_bytes(p), self.summaries.get(&p.item_index).map_or(0, |s| s.total_size_bytes))
        }).collect();
        if !matches_offered_size(&sizes) {
            return false;
        }
        let mut seen = HashSet::new();
        for p in &payloads {
            if !seen.insert(p.item_index) || !self.accepted_indices.contains(&p.item_index)
                || self.summaries.get(&p.item_index).is_none_or(|s| {
                    s.team_item_id != p.team_item_id || s.content_hash != p.content_hash
                        || s.primary_type != p.primary_type || s.total_size_bytes != p.total_size_bytes
                })
                || p.validate_file_paths().is_err()
                || !inline_content_matches(p)
                || (self.inline_received && self.payloads.get(&p.item_index) != Some(p))
            {
                return false;
            }
        }
        if !self.inline_received {
            for payload in payloads {
                self.expected_blobs.extend(expected_blobs_for_payload(payload.item_index, &payload));
                self.payloads.insert(payload.item_index, payload);
            }
            self.inline_received = true;
        }
        true
    }

    fn from_decision(
        offer: &PendingIncomingTeamOffer,
        decision: &TeamConsentDecision,
    ) -> Option<Self> {
        let snapshot = &offer.snapshot;
        let summaries: HashMap<_, _> = offer
            .items
            .iter()
            .map(|s| (s.item_index, s.clone()))
            .collect();
        let accepted_indices: HashSet<_> = match decision {
            TeamConsentDecision::AcceptAll => summaries.keys().copied().collect(),
            TeamConsentDecision::AcceptSubset { accepted_indices } => {
                accepted_indices.iter().copied().collect()
            }
            TeamConsentDecision::Declined { .. } => return None,
        };
        if accepted_indices.is_empty()
            || accepted_indices.iter().any(|i| !summaries.contains_key(i))
        {
            return None;
        }
        Some(Self {
            team_circle_id: snapshot.team_circle_id,
            team_name: snapshot.team_circle_name.clone(),
            sender_user_id: snapshot.sender_user_id,
            sender_user_name: snapshot.sender_display_name.clone(),
            sender_device_id: snapshot.sender_device_id,
            sender_device_name: snapshot.sender_device_name.clone(),
            expires_at_ms: snapshot.expires_at_ms,
            accepted_indices,
            summaries,
            payloads: HashMap::new(),
            expected_blobs: HashMap::new(),
            received_blobs: HashSet::new(),
            inline_received: false,
            finalized: false,
            held_for_review: false,
            reviewed: false,
            left_out: HashSet::new(),
        })
    }
}

type TeamDial = tokio::sync::Mutex<Option<String>>;

// Reserve capacity before spawning. A slow peer must not fill the runtime
// with waiters, or prevent consent replies from making progress behind offers.
const TEAM_RETRIES_PER_KIND: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
enum TeamRetryKind {
    Offer,
    Response,
    Closure,
}

struct TeamRetryClaim {
    runtime: Arc<TeamRuntime>,
    id: DispatchId,
}

impl Drop for TeamRetryClaim {
    fn drop(&mut self) {
        self.runtime.retrying.lock().expect("team retry lock").remove(&self.id);
    }
}

// Reserve capacity before streaming, so a storage outage can never turn
// acknowledged deliveries into an unbounded queue of payloads. Each slot
// retains at most the already-validated aggregate, never clipboard data.
const TEAM_RECEIPT_CAPACITY: usize = 256;
const TEAM_RECEIPTS_PER_PEER: usize = TEAM_RECEIPT_CAPACITY / 4;
struct ReceiptSlot {
    peer: DeviceId,
    digest: Option<([u8; 32], u64)>,
}
type ReceiptQueue = Mutex<HashMap<DispatchId, ReceiptSlot>>;

// Only active work needs a reservation. After a timeout, a late ACK is
// still validated against the durable selection and payload hashes.
struct ReceiptAttempt<'a>(&'a ReceiptQueue, DispatchId);

impl Drop for ReceiptAttempt<'_> {
    fn drop(&mut self) {
        let mut entries = self.0.lock().expect("receipt queue");
        if entries.get(&self.1).is_some_and(|slot| slot.digest.is_none()) {
            entries.remove(&self.1);
        }
    }
}

#[cfg(test)]
struct ReceiptPause {
    recovery: bool,
    decoded: oneshot::Sender<[u8; 32]>,
    resume: std::sync::mpsc::Receiver<()>,
}

#[cfg(test)]
struct DispatchPublicationPause {
    persisted: oneshot::Sender<DispatchId>,
    resume: oneshot::Receiver<()>,
}

pub(super) struct TeamRuntime {
    unstaged_receipts: ReceiptQueue,
    receipt_handlers: RwLock<()>,
    #[cfg(test)]
    receipt_pause: Mutex<Option<ReceiptPause>>,
    #[cfg(test)]
    lose_expiry_reset: AtomicBool,
    #[cfg(test)]
    dispatch_publication_pause: Mutex<Option<DispatchPublicationPause>>,
    user_keys: RwLock<UserIdentityKeys>,
    user_profile: RwLock<TeamUserProfile>,
    user_updated_at_ms: RwLock<u64>,
    team_blob_store: BlobStore,
    data_dir: PathBuf,
    /// Set when a stored file may no longer be needed.
    files_changed: AtomicBool,
    /// Held for reading while a received file has no inbox item yet.
    files_in_use: AsyncRwLock<()>,
    /// Bytes promised to files that are arriving now.
    incoming_bytes: Arc<AtomicU64>,
    active_room_codes: Mutex<HashMap<TeamCircleId, ActiveTeamJoinCredential>>,
    join_rate_limiter: Mutex<TeamJoinRateLimiter>,
    /// Counts wrong room codes per team, whatever address they come from.
    room_code_limiter: Mutex<TeamJoinRateLimiter>,
    pending_nearby_joins: Mutex<HashMap<Uuid, PendingTeamNearbyJoin>>,
    /// Strictly keyed by `(peer_device_id, team_circle_id)` per Wave 2 firewall spec.
    team_links: AsyncRwLock<HashMap<(DeviceId, TeamCircleId), ActiveTeamPeerLink>>,
    team_dials: Mutex<HashMap<(DeviceId, TeamCircleId), std::sync::Weak<TeamDial>>>,
    retrying: Mutex<HashMap<DispatchId, (TeamRetryKind, DeviceId)>>,
    inflight_changed: Notify,
    roster_changed: tokio::sync::watch::Sender<()>,
    // Under the registry lock, None means retry the current signed snapshot.
    // Some(status) is a credential wipe for a removed local member.
    pending_governance: Mutex<HashMap<TeamCircleId, Option<TeamCircleStatus>>>,
    team_peer_addrs: Mutex<HashMap<(DeviceId, TeamCircleId), Vec<SocketAddr>>>,
    discovered_team_rooms: RwLock<HashMap<TeamCircleId, DiscoveredTeamRoom>>,
    pending_incoming_offers: Mutex<HashMap<DispatchId, PendingIncomingTeamOffer>>,
    outgoing_dispatches: Mutex<HashMap<DispatchId, OutgoingDispatchState>>,
    inflight_outgoing_dispatches: Mutex<HashSet<DispatchId>>,
    batch_receipts: Mutex<HashMap<BatchId, TeamDispatchBatchReceipt>>,
    incoming_collectors: Mutex<HashMap<DispatchId, IncomingDispatchCollector>>,
    sending_responses: Mutex<HashMap<DispatchId, tokio::sync::watch::Receiver<bool>>>,
    team_mdns: Mutex<Option<TeamMdnsDiscovery>>,
}

impl TeamRuntime {
    fn claim_retry(
        self: &Arc<Self>, id: DispatchId, kind: TeamRetryKind, peer: DeviceId,
    ) -> Option<TeamRetryClaim> {
        let mut active = self.retrying.lock().expect("team retry lock");
        let lane = active.values().filter(|(k, _)| *k == kind);
        if active.contains_key(&id)
            || lane.clone().count() >= TEAM_RETRIES_PER_KIND
            || lane.filter(|(_, device)| *device == peer).count() >= TEAM_RETRIES_PER_KIND / 4
        {
            return None;
        }
        active.insert(id, (kind, peer));
        Some(TeamRetryClaim { runtime: self.clone(), id })
    }

    // Concurrent callers for a peer share one attempt, including its failure.
    // The next independent attempt gets a fresh slot after the last waiter exits.
    fn dial_slot(&self, peer: DeviceId, team: TeamCircleId) -> Arc<TeamDial> {
        let mut dials = self.team_dials.lock().expect("team dials lock");
        dials.retain(|_, slot| slot.strong_count() > 0);
        let slot = dials.entry((peer, team)).or_default();
        slot.upgrade().unwrap_or_else(|| {
            let dial = Arc::new(TeamDial::new(None));
            *slot = Arc::downgrade(&dial);
            dial
        })
    }

    pub(super) fn load_or_init(
        storage: &Storage,
        identity: &DeviceIdentity,
        config: &EngineConfig,
        team_circles: &Arc<RwLock<TeamCircleRegistry>>,
    ) -> Result<Self, EngineError> {
        let now = now_unix_ms();
        let (user_keys, user_profile, updated_at_ms) =
            load_or_create_user_identity(storage, identity, &config.device_name, now)?;

        // Dedicated encrypted blob store strictly isolated from Personal `<data_dir>/blobs`.
        let team_blob_key = hkdf_sha256_32(
            b"unisync-team-blobs-salt-v1",
            identity.blob_master_key(),
            b"unisync-team-blobs-v1",
        )?;
        let team_blob_store = BlobStore::new(config.data_dir.join("team-blobs"), team_blob_key)?;
        files::clean_up_after_restart(storage, &config.data_dir);

        // Hydrate active Team Circles from SQLCipher into the shared `TeamCircleRegistry`.
        let _ = storage.purge_expired_team_data(now);
        // A verified removal can outlive a failed roster write. Replay it
        // before loading any old roster or allowing a peer to authenticate.
        let mut pending_governance = HashMap::new();
        let mut replacements = Vec::new();
        for (tid, change) in storage.pending_team_removals()? {
            match change {
                PendingTeamRemoval::Replace(snapshot) => {
                    let mgr = TeamCircleManager::from_snapshot(*snapshot)?;
                    let role = mgr.role_of_device(&identity.device_id()).unwrap_or(TeamRole::Member);
                    if storage.save_team_circle_snapshot(mgr.snapshot(), role).is_err() {
                        pending_governance.insert(tid, None);
                        replacements.push(mgr);
                    }
                }
                PendingTeamRemoval::Wipe(status) => {
                    if storage.wipe_team_circle_credentials(tid, status, now).is_err() {
                        pending_governance.insert(tid, Some(status));
                    }
                }
            }
        }
        let stored_circles = storage.list_team_circles(true)?;
        {
            let mut reg = team_circles.write().expect("team_circles lock");
            for mgr in replacements {
                if !mgr.is_dissolved() && mgr.is_active_device(&identity.device_id())
                    && mgr.policy().expires_at_ms.is_none_or(|exp| exp > now)
                {
                    reg.insert(mgr);
                }
            }
            for rec in stored_circles {
                if pending_governance.contains_key(&rec.team_circle_id)
                    || rec.expires_at_ms.is_some_and(|exp| exp <= now)
                {
                    continue;
                }
                if let Ok(Some(snap)) = storage.load_team_circle_snapshot(rec.team_circle_id) {
                    match TeamCircleManager::from_snapshot(snap) {
                        Ok(mgr) if !mgr.is_dissolved() => {
                            reg.insert(mgr);
                        }
                        Ok(_) => {}
                        Err(err) => {
                            warn!(
                                team_circle_id = %rec.team_circle_id,
                                "skipping invalid stored TeamCircleSnapshot: {err}"
                            );
                        }
                    }
                }
            }
        }

        // PRO-124 Item 1: Rehydrate ALL unexpired incoming `AwaitingConsent` dispatches + their
        // persisted `team_dispatch_items` into `pending_incoming_offers` so a receiver restart
        // (e.g. iOS suspend/resume) never loses pending offers or cancels sender retries.
        let mut pending_incoming_offers = HashMap::new();
        let mut outgoing_dispatches = HashMap::new();
        let mut incoming_collectors = HashMap::new();
        let mut batch_receipts = HashMap::new();
        let self_device_id = identity.device_id();
        storage.retire_unbound_team_offers(self_device_id, now)?;
        storage.recover_team_consents(self_device_id, now)?;
        {
            let reg = team_circles.read().expect("team_circles lock");
            {
                let incoming_rows = storage.list_incoming_dispatches_for_recovery(now, true)?;
                for row in incoming_rows {
                    if row.recipient_device_id != self_device_id {
                        continue;
                    }
                    let Some(mgr) = reg.get(&row.team_circle_id) else {
                        continue;
                    };
                    if mgr.is_dissolved()
                        || !mgr.is_active_device(&self_device_id)
                        || mgr.policy().expires_at_ms.is_some_and(|exp| exp <= now)
                        || !mgr
                            .find_device(&row.sender_device_id)
                            .is_some_and(|(m, _)| m.profile.user_id == row.sender_user_id)
                    {
                        continue;
                    }
                    let Ok(item_rows) = storage.list_dispatch_items(row.dispatch_id) else {
                        continue;
                    };
                    if item_rows.is_empty() || item_rows.len() != row.total_items as usize {
                        continue;
                    }
                    let items: Vec<TeamOfferItemSummary> =
                        item_rows.into_iter().map(|i| i.summary).collect();
                    let snapshot = build_arrival_offer_snapshot(
                        &row,
                        mgr.policy().name.clone(),
                        mgr.policy().monogram.clone(),
                        &items,
                    );
                    let offer = PendingIncomingTeamOffer { snapshot, items };
                    if row.status == TeamDispatchStatus::Streaming {
                        // Never infer an earlier selection from today's trust settings.
                        if let Some((decision, _)) = storage.team_consent(row.dispatch_id)? {
                            if let Some(col) =
                                IncomingDispatchCollector::from_decision(&offer, &decision)
                            {
                                incoming_collectors.insert(row.dispatch_id, col);
                            }
                        }
                    } else {
                        pending_incoming_offers.insert(row.dispatch_id, offer);
                    }
                }
            }

            // PRO-124 Item 5: Rehydrate unexpired outgoing `offering` / `queued_offline` /
            // `awaiting_consent` dispatches on sender restart so retries and incoming
            // `TeamDispatchResponse` messages are never silently dropped.
            {
                for batch_id in storage.recent_team_batches(
                    now.saturating_sub(TEAM_RECEIPT_HISTORY_MS), TEAM_RECEIPT_HISTORY,
                )? {
                    if let Some(receipt) = restored_batch_receipt(storage, &reg, batch_id)? {
                        batch_receipts.insert(batch_id, receipt);
                    }
                }
                let out_rows = storage.list_recoverable_outgoing_dispatches(now)?;
                for row in out_rows {
                    if row.sender_device_id != self_device_id {
                        continue;
                    }
                    let Some(mgr) = reg.get(&row.team_circle_id) else {
                        continue;
                    };
                    if mgr.is_dissolved()
                        || !mgr.is_active_device(&self_device_id)
                        || mgr.policy().expires_at_ms.is_some_and(|exp| exp <= now)
                        || !mgr
                            .find_device(&row.recipient_device_id)
                            .is_some_and(|(m, _)| m.profile.user_id == row.recipient_user_id)
                    {
                        continue;
                    }
                    let Ok(item_rows) = storage.list_dispatch_items(row.dispatch_id) else {
                        continue;
                    };
                    if item_rows.is_empty() || item_rows.len() != row.total_items as usize {
                        continue;
                    }
                    if let Some(batch_id) = row.batch_id.filter(|id| !batch_receipts.contains_key(id)) {
                        if let Some(receipt) = restored_batch_receipt(storage, &reg, batch_id)? {
                            batch_receipts.insert(batch_id, receipt);
                        }
                    }
                    // Pending consent and interrupted streams need only the durable
                    // manifest until a peer decision calls for an actual transfer.
                    if row.accepted_items != 0 || row.status == TeamDispatchStatus::AwaitingConsent {
                        continue;
                    }
                    outgoing_dispatches.insert(
                        row.dispatch_id,
                        OutgoingDispatchState {
                            batch_id: row.batch_id.unwrap_or_default(),
                            team_circle_id: row.team_circle_id,
                            recipient_device_id: row.recipient_device_id,
                            consent_tx: None,
                            // Reload durable decisions on every retry. Only live responses
                            // may bypass reconciliation via the pending-decision handoff.
                            pending_decision: None,
                            complete_tx: None,
                            cancel_flag: Arc::new(AtomicBool::new(false)),
                            cancel_notify: Arc::new(Notify::new()),
                        },
                    );
                }
            }
        }

        Ok(Self {
            user_keys: RwLock::new(user_keys),
            user_profile: RwLock::new(user_profile),
            user_updated_at_ms: RwLock::new(updated_at_ms),
            team_blob_store,
            data_dir: config.data_dir.clone(),
            files_changed: AtomicBool::new(true),
            files_in_use: AsyncRwLock::new(()),
            incoming_bytes: Arc::new(AtomicU64::new(0)),
            active_room_codes: Mutex::new(HashMap::new()),
            join_rate_limiter: Mutex::new(TeamJoinRateLimiter::new()),
            room_code_limiter: Mutex::new(TeamJoinRateLimiter::with_limits(
                TEAM_ROOM_CODE_MAX_FAILURES,
                TEAM_ROOM_CODE_WINDOW_MS,
            )),
            pending_nearby_joins: Mutex::new(HashMap::new()),
            unstaged_receipts: Mutex::new(HashMap::new()),
            receipt_handlers: RwLock::new(()),
            #[cfg(test)]
            receipt_pause: Mutex::new(None),
            #[cfg(test)]
            lose_expiry_reset: AtomicBool::new(false),
            #[cfg(test)]
            dispatch_publication_pause: Mutex::new(None),
            team_links: AsyncRwLock::new(HashMap::new()),
            team_dials: Mutex::new(HashMap::new()),
            retrying: Mutex::new(HashMap::new()),
            inflight_changed: Notify::new(),
            roster_changed: tokio::sync::watch::channel(()).0,
            pending_governance: Mutex::new(pending_governance),
            team_peer_addrs: Mutex::new(HashMap::new()),
            discovered_team_rooms: RwLock::new(HashMap::new()),
            pending_incoming_offers: Mutex::new(pending_incoming_offers),
            outgoing_dispatches: Mutex::new(outgoing_dispatches),
            inflight_outgoing_dispatches: Mutex::new(HashSet::new()),
            batch_receipts: Mutex::new(batch_receipts),
            incoming_collectors: Mutex::new(incoming_collectors),
            sending_responses: Mutex::new(HashMap::new()),
            team_mdns: Mutex::new(None),
        })
    }
}

fn device_receipt(row: &TeamDispatchRow, platform: PlatformKind) -> TeamDispatchDeviceReceipt {
    TeamDispatchDeviceReceipt {
        dispatch_id: row.dispatch_id,
        recipient_user_id: row.recipient_user_id,
        recipient_user_name: row.recipient_user_name.clone(),
        recipient_initials: compute_initials(&row.recipient_user_name),
        recipient_device_id: row.recipient_device_id,
        recipient_device_name: row.recipient_device_name.clone(),
        recipient_platform: platform,
        item_count: row.total_items,
        accepted_item_count: row.accepted_items,
        total_bytes: row.total_bytes,
        transferred_bytes: row.transferred_bytes.min(row.total_bytes),
        status: row.status,
        blake3_receipt: row.aggregate_blake3.map(hex::encode),
        error: row.error_reason.clone(),
        updated_at_ms: row.updated_at_ms,
    }
}

/// Rebuilds the receipt of a batch, including recipients that already finished.
fn restored_batch_receipt(
    storage: &Storage,
    circles: &TeamCircleRegistry,
    batch_id: BatchId,
) -> Result<Option<TeamDispatchBatchReceipt>, EngineError> {
    let rows = storage.list_dispatches_for_batch(batch_id)?;
    let Some(first) = rows.first() else { return Ok(None) };
    let Some(mgr) = circles.get(&first.team_circle_id) else { return Ok(None) };
    let device_receipts = rows.iter()
        .map(|r| {
            // A revoked recipient is absent from the latest roster.
            // Its original platform is in the signed epoch history.
            let platform = mgr.snapshot().epoch_chain.iter().rev()
                .flat_map(|ep| &ep.body.users)
                .flat_map(|user| &user.devices)
                .find(|dev| dev.profile.device_id == r.recipient_device_id)
                .map_or(PlatformKind::Headless, |dev| dev.profile.platform);
            device_receipt(r, platform)
        })
        .collect();
    Ok(Some(TeamDispatchBatchReceipt {
        batch_id,
        team_circle_id: first.team_circle_id,
        team_circle_name: mgr.policy().name.clone(),
        created_at_ms: first.created_at_ms,
        ttl_secs: first.expires_at_ms
            .map_or(0, |exp| exp.saturating_sub(first.created_at_ms) / 1000),
        device_receipts,
    }))
}

fn build_arrival_offer_snapshot(
    row: &TeamDispatchRow,
    team_name: String,
    team_monogram: String,
    items: &[TeamOfferItemSummary],
) -> TeamArrivalOfferSnapshot {
    let has_sensitive_items = items.iter().any(|i| i.marked_sensitive);
    let offer_items: Vec<TeamArrivalOfferItem> = items
        .iter()
        .map(|s| TeamArrivalOfferItem {
            item_index: s.item_index,
            team_item_id: s.team_item_id,
            primary_type: s.primary_type,
            preview_text: s.title_preview.clone(),
            file_name: s.file_names.first().cloned(),
            total_size_bytes: s.total_size_bytes,
            thumbnail_bytes: s.thumbnail_bytes.clone(),
            marked_sensitive: s.marked_sensitive,
        })
        .collect();
    TeamArrivalOfferSnapshot {
        dispatch_id: row.dispatch_id,
        team_circle_id: row.team_circle_id,
        team_circle_name: team_name,
        team_circle_monogram: team_monogram,
        sender_user_id: row.sender_user_id,
        sender_display_name: row.sender_user_name.clone(),
        sender_initials: compute_initials(&row.sender_user_name),
        sender_device_id: row.sender_device_id,
        sender_device_name: row.sender_device_name.clone(),
        note: row.note.clone(),
        offered_at_ms: row.updated_at_ms,
        expires_at_ms: row.expires_at_ms,
        total_bytes: row.total_bytes,
        items: offer_items,
        has_sensitive_items,
    }
}

fn load_or_create_user_identity(
    storage: &Storage,
    identity: &DeviceIdentity,
    device_name: &str,
    now_ms: u64,
) -> Result<(UserIdentityKeys, TeamUserProfile, u64), EngineError> {
    let wrap_key = Zeroizing::new(hkdf_sha256_32(
        b"",
        identity.db_master_key(),
        LOCAL_USER_WRAP_INFO,
    )?);

    let maybe_keys = storage
        .read_config(LOCAL_USER_SECRET_KV_KEY)?
        .and_then(|b64| BASE64_STD.decode(b64).ok())
        .and_then(|raw| {
            if raw.len() < 24 + 16 {
                return None;
            }
            let nonce: [u8; 24] = raw[..24].try_into().ok()?;
            let plain = Zeroizing::new(
                xchacha_open(&wrap_key, &nonce, LOCAL_USER_WRAP_INFO, &raw[24..]).ok()?,
            );
            let arr: [u8; 32] = plain.as_slice().try_into().ok()?;
            Some(UserIdentityKeys::from_secret_bytes(arr))
        });

    let keys = match maybe_keys {
        Some(k) => k,
        None => {
            let generated = UserIdentityKeys::generate();
            persist_wrapped_user_keys(storage, &wrap_key, &generated)?;
            generated
        }
    };

    if let Some(stored) = storage.load_user_identity()? {
        if stored.user_id == keys.user_id() && stored.user_ed25519_pub == keys.public_bytes() {
            let profile = TeamUserProfile {
                user_id: stored.user_id,
                display_name: stored.display_name,
                avatar_seed: stored.avatar_seed,
                user_ed25519_pub: stored.user_ed25519_pub,
            };
            return Ok((keys, profile, stored.updated_at_ms));
        }
    }

    let display_name = default_user_display_name(device_name);
    let avatar_seed = u32::from_be_bytes([
        keys.user_id().0[0],
        keys.user_id().0[1],
        keys.user_id().0[2],
        keys.user_id().0[3],
    ]);
    let profile = keys.make_profile(display_name, avatar_seed)?;
    storage.save_user_identity(&StoredUserIdentity {
        user_id: profile.user_id,
        display_name: profile.display_name.clone(),
        avatar_seed: profile.avatar_seed,
        user_ed25519_pub: profile.user_ed25519_pub,
        updated_at_ms: now_ms,
    })?;
    Ok((keys, profile, now_ms))
}

fn persist_wrapped_user_keys(
    storage: &Storage,
    wrap_key: &[u8; 32],
    keys: &UserIdentityKeys,
) -> Result<(), EngineError> {
    storage.write_config(LOCAL_USER_SECRET_KV_KEY, &wrap_user_keys(wrap_key, keys)?)?;
    Ok(())
}

fn wrap_user_keys(
    wrap_key: &[u8; 32],
    keys: &UserIdentityKeys,
) -> Result<String, EngineError> {
    let secret = Zeroizing::new(keys.secret_bytes());
    let (nonce, ct) = xchacha_seal(wrap_key, LOCAL_USER_WRAP_INFO, &*secret)?;
    let mut combined = Vec::with_capacity(24 + ct.len());
    combined.extend_from_slice(&nonce);
    combined.extend_from_slice(&ct);
    Ok(BASE64_STD.encode(combined))
}

fn default_user_display_name(device_name: &str) -> String {
    let env_name = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .ok()
        .and_then(|s| validate_team_name(&s).ok());
    env_name
        .or_else(|| validate_team_name(device_name).ok())
        .unwrap_or_else(|| "UniSync User".to_string())
}

fn compute_initials(name: &str) -> String {
    let parts: Vec<&str> = name.split_whitespace().filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return "TM".to_string();
    }
    if parts.len() == 1 {
        return parts[0]
            .chars()
            .take(2)
            .collect::<String>()
            .to_uppercase();
    }
    let first = parts[0].chars().next().unwrap_or('T');
    let last = parts[parts.len() - 1].chars().next().unwrap_or('M');
    format!("{first}{last}").to_uppercase()
}

fn short_fingerprint(user_id: UserId) -> String {
    format!("#{}", user_id.to_hex()[..4].to_uppercase())
}

fn sanitize_room_code_digits(raw: &str) -> Option<String> {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    (digits.len() == 6).then_some(digits)
}

fn is_team_peer_addr_allowed(
    remote_ip: IpAddr,
    bound: SocketAddr,
    lan_only: bool,
    allow_mesh_vpn: bool,
) -> bool {
    let canonical = remote_ip.to_canonical();
    if canonical.is_loopback() {
        return bound.ip().is_loopback();
    }
    if canonical.is_unspecified() || canonical.is_multicast() {
        return false;
    }
    let tier = super::connectivity::route_tier(canonical);
    match tier {
        // Without the restriction any private route will do.
        TransportTier::Lan => !lan_only || shares_local_subnet(canonical),
        TransportTier::MeshVpn => !lan_only || allow_mesh_vpn,
        _ => !lan_only,
    }
}

/// Whether `ip` is directly attached to one of this device's networks. A
/// private address behind another router does not count as the same network.
fn shares_local_subnet(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) if v4.is_link_local() => return true,
        IpAddr::V6(v6) if v6.is_unicast_link_local() => return true,
        _ => {}
    }
    type Nets = Option<(Instant, Vec<(IpAddr, u8)>)>;
    static NETS: Mutex<Nets> = Mutex::new(None);
    let mut nets = NETS.lock().expect("local networks lock");
    if nets.as_ref().is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(5)) {
        let found = if_addrs::get_if_addrs().unwrap_or_default().into_iter()
            .filter(|i| !i.is_loopback())
            .map(|i| match i.addr {
                if_addrs::IfAddr::V4(a) => (IpAddr::V4(a.ip), u32::from(a.netmask).count_ones() as u8),
                if_addrs::IfAddr::V6(a) => (IpAddr::V6(a.ip), u128::from(a.netmask).count_ones() as u8),
            })
            .collect();
        *nets = Some((Instant::now(), found));
    }
    nets.as_ref().is_some_and(|(_, nets)| nets.iter().any(|&(local, prefix)| in_subnet(ip, local, prefix)))
}

fn in_subnet(ip: IpAddr, local: IpAddr, prefix: u8) -> bool {
    match (ip, local) {
        (IpAddr::V4(a), IpAddr::V4(b)) if (1..=32).contains(&prefix) => {
            (u32::from(a) ^ u32::from(b)) >> (32 - u32::from(prefix)) == 0
        }
        (IpAddr::V6(a), IpAddr::V6(b)) if (1..=128).contains(&prefix) => {
            (u128::from(a) ^ u128::from(b)) >> (128 - u32::from(prefix)) == 0
        }
        _ => false,
    }
}

fn build_team_offer_summary(
    item_index: u32,
    rec: &PasteRecord,
    marked_sensitive: bool,
) -> Result<TeamOfferItemSummary, EngineError> {
    rec.validate_file_paths().map_err(EngineError::State)?;
    // The offer arrives before the recipient agrees to anything. It must not
    // contain the sensitive content itself.
    let title_preview = rec
        .plain_text_preview()
        .filter(|_| !marked_sensitive)
        .map(|s| s.chars().take(160).collect::<String>())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| match (marked_sensitive, rec.primary_type) {
            (false, kind) => format!("{kind:?} item"),
            (true, PasteType::Image) => "Sensitive image".into(),
            (true, PasteType::File) => "Sensitive file".into(),
            (true, _) => "Sensitive text".into(),
        });
    let mut thumbnail_bytes = None;
    let mut file_names = Vec::new();
    for rep in &rec.representations {
        if let Some(bref) = &rep.blob_ref {
            if thumbnail_bytes.is_none() && !marked_sensitive {
                if let Some(thumb) = &bref.thumbnail_bytes {
                    if thumb.len() <= MAX_TEAM_THUMBNAIL_BYTES {
                        thumbnail_bytes = Some(thumb.clone());
                    }
                }
            }
            if rep.rep_type == PasteType::File && rep.mime_type != SPILLED_MANIFEST_MIME {
                if !bref.file_manifest.is_empty() {
                    for entry in &bref.file_manifest {
                        file_names.push(entry.relative_path.clone());
                    }
                } else if let Some(name) = &bref.file_name {
                    file_names.push(name.clone());
                }
            }
        }
    }
    let summary = TeamOfferItemSummary {
        item_index,
        team_item_id: Uuid::now_v7(),
        primary_type: rec.primary_type,
        title_preview,
        content_hash: rec.content_hash,
        total_size_bytes: rec.total_size_bytes,
        is_code_snippet: rec.is_code_snippet,
        code_language: rec.code_language.clone(),
        color_info: rec.color_info.clone(),
        thumbnail_bytes,
        file_names,
        marked_sensitive,
    };
    summary.validate_file_paths().map_err(EngineError::State)?;
    Ok(summary)
}

fn build_sanitized_team_payload(
    item_index: u32,
    team_item_id: Uuid,
    rec: &PasteRecord,
) -> TeamItemPayload {
    // Strip sender-private metadata: NO `tags`, NO `relay_seen`, NO `source_app_id`, NO Personal `HlcTimestamp`.
    TeamItemPayload {
        item_index,
        team_item_id,
        primary_type: rec.primary_type,
        content_hash: rec.content_hash,
        representations: rec.representations.clone(),
        is_code_snippet: rec.is_code_snippet,
        code_language: rec.code_language.clone(),
        color_info: rec.color_info.clone(),
        ocr_text: rec.ocr_text.clone(),
        total_size_bytes: rec.total_size_bytes,
    }
}

// Bind the complete sanitized payload, including OCR and other derived
// metadata that can change independently of the primary content hash.
fn team_payload_digest(payload: &TeamItemPayload) -> Result<[u8; 32], EngineError> {
    let mut digest = blake3::Hasher::new();
    ciborium::into_writer(payload, &mut digest)
        .map_err(|e| EngineError::State(format!("Could not bind Team payload: {e}")))?;
    Ok(*digest.finalize().as_bytes())
}

fn extract_planned_blobs(rec: &PasteRecord) -> (Option<[u8; 32]>, Vec<PlannedBlobSlice>) {
    let mut primary_hash = None;
    let mut slices = Vec::new();
    for rep in &rec.representations {
        if rep.mime_type == SPILLED_MANIFEST_MIME {
            continue;
        }
        let Some(bref) = &rep.blob_ref else {
            continue;
        };
        if primary_hash.is_none() {
            primary_hash = Some(bref.blob_hash);
        }
        if bref.file_manifest.is_empty() {
            slices.push(PlannedBlobSlice {
                file_index: slices.len() as u32,
                blob_hash: bref.blob_hash,
                size_bytes: bref.total_size_bytes,
            });
        } else {
            for (idx, entry) in bref.file_manifest.iter().enumerate() {
                if !entry.is_dir {
                    slices.push(PlannedBlobSlice {
                        file_index: idx as u32,
                        blob_hash: entry.blake3,
                        size_bytes: entry.size_bytes,
                    });
                }
            }
        }
    }
    (primary_hash, slices)
}

fn valid_team_manifest(row: &TeamDispatchRow, items: &[TeamDispatchItemRow]) -> bool {
    let mut ids = HashSet::new();
    !items.is_empty()
        && items.len() <= MAX_TEAM_DISPATCH_ITEMS
        && items.len() == row.total_items as usize
        && items.iter().enumerate().all(|(idx, item)| {
            let summary = &item.summary;
            item.dispatch_id == row.dispatch_id
                && item.item_index as usize == idx
                && item.item_index == summary.item_index
                && item.team_item_id == summary.team_item_id
                && ids.insert(item.team_item_id)
                && item.content_hash == summary.content_hash
                && item.primary_type == summary.primary_type
                && item.total_size_bytes == summary.total_size_bytes
                && item.sender_overridden_secret == summary.marked_sensitive
        })
}

// Check the durable choice against each ledger independently. Unselected
// incoming items remain Pending, while the sender marks them Skipped.
fn matches_saved_receipt(
    row: &TeamDispatchRow,
    items: &[TeamDispatchItemRow],
    decision: &TeamConsentDecision,
    verified: &[(u32, [u8; 32])],
    aggregate: [u8; 32],
) -> bool {
    let selected: HashSet<_> = match decision {
        TeamConsentDecision::AcceptAll => items.iter().map(|i| i.item_index).collect(),
        TeamConsentDecision::AcceptSubset { accepted_indices } => {
            let indices: HashSet<_> = accepted_indices.iter().copied().collect();
            if indices.len() != accepted_indices.len() {
                return false;
            }
            indices
        }
        TeamConsentDecision::Declined { .. } => return false,
    };
    if verified.is_empty()
        || selected.len() != verified.len()
        || row.accepted_items as usize != verified.len()
        || compute_aggregate_blake3(verified) != aggregate
    {
        return false;
    }
    let mut receipts = verified.iter();
    items.iter().all(|item| {
        let accepted = selected.contains(&item.item_index);
        if accepted && receipts.next() != Some(&(item.item_index, item.content_hash)) {
            return false;
        }
        let (expected, hash) = match (row.direction, accepted) {
            (TeamDispatchDirection::Incoming, true) => {
                (TeamDispatchItemDecision::Verified, Some(item.content_hash))
            }
            (TeamDispatchDirection::Incoming, false) => (TeamDispatchItemDecision::Pending, None),
            (TeamDispatchDirection::Outgoing, true) => (TeamDispatchItemDecision::Accepted, None),
            (TeamDispatchDirection::Outgoing, false) => (TeamDispatchItemDecision::Skipped, None),
        };
        item.decision == expected && item.verified_blake3 == hash
    }) && receipts.next().is_none()
}

fn compute_aggregate_blake3(verified_items: &[(u32, [u8; 32])]) -> [u8; 32] {
    let mut sorted = verified_items.to_vec();
    sorted.sort_by_key(|(idx, _)| *idx);
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unisync-team-dispatch-aggregate-v1");
    for (idx, digest) in sorted {
        hasher.update(&idx.to_be_bytes());
        hasher.update(&digest);
    }
    *hasher.finalize().as_bytes()
}

type ExpectedBlobKey = (u32, u32);
type ExpectedBlobSpec = ([u8; 32], u64, Option<String>);

fn expected_blobs_for_payload(
    item_index: u32,
    payload: &TeamItemPayload,
) -> Vec<(ExpectedBlobKey, ExpectedBlobSpec)> {
    let mut out = Vec::new();
    let mut next_idx = 0u32;
    for rep in &payload.representations {
        if rep.mime_type == SPILLED_MANIFEST_MIME {
            continue;
        }
        let Some(bref) = &rep.blob_ref else {
            continue;
        };
        if bref.file_manifest.is_empty() {
            let rel = (rep.rep_type == PasteType::File)
                .then(|| bref.file_name.clone().unwrap_or_else(|| "file.bin".into()));
            out.push(((item_index, next_idx), (bref.blob_hash, bref.total_size_bytes, rel)));
            next_idx += 1;
        } else {
            for (idx, entry) in bref.file_manifest.iter().enumerate() {
                if !entry.is_dir {
                    out.push((
                        (item_index, idx as u32),
                        (entry.blake3, entry.size_bytes, Some(entry.relative_path.clone())),
                    ));
                }
            }
        }
    }
    out
}

impl UniSyncEngine {
    // ── User Identity & Team Circle Registry Accessors ──────────────────────────────────────────

    /// Returns the shared `TeamCircleRegistry` handle (strictly isolated from Personal `CircleManager`).
    pub fn team_circles_registry(&self) -> Arc<RwLock<TeamCircleRegistry>> {
        self.team_circles.clone()
    }

    /// Returns the local human [`TeamUserProfile`] shared inside Team Circles.
    pub fn user_identity(&self) -> TeamUserProfile {
        self.team_runtime
            .user_profile
            .read()
            .expect("user profile lock")
            .clone()
    }

    /// Personal devices may share a Teams person. When a device goes solo,
    /// it must not join as its former owner or inherit that owner's Team role.
    /// Never replace the signer of an existing Team membership.
    pub(super) fn save_revoked_personal_circle(
        &self,
        snapshot: &unisync_protocol::CircleSnapshot,
    ) -> Result<(), EngineError> {
        let teams = self.team_circles.read().expect("team_circles lock");
        if !teams.is_empty() {
            // This key is still needed to authenticate existing memberships.
            // Keep it local until the last of those memberships ends.
            self.storage.save_circle_and_config(snapshot, &[(SOLO_TEAM_IDENTITY, SEPARATION_PENDING)])?;
            return Ok(());
        }
        let mut keys = self.team_runtime.user_keys.write().expect("user keys lock");
        let mut profile = self.team_runtime.user_profile.write().expect("user profile lock");
        let mut updated = self.team_runtime.user_updated_at_ms.write().expect("user ts lock");
        // Prepare the replacement before committing. Once the solo circle is durable,
        // no later error may leave the old personal circle installed in memory.
        let fresh = UserIdentityKeys::generate();
        let wrap_key = Zeroizing::new(hkdf_sha256_32(
            b"", self.identity.db_master_key(), LOCAL_USER_WRAP_INFO,
        )?);
        let wrapped = wrap_user_keys(&wrap_key, &fresh)?;
        let avatar_seed = u32::from_be_bytes(fresh.user_id().0[..4].try_into().unwrap());
        let name = default_user_display_name(&self.local_profile().device_name);
        let person = fresh.make_profile(name, avatar_seed)?;
        let marker = fresh.user_id().to_hex();
        self.storage.save_circle_and_config(snapshot, &[
            (LOCAL_USER_SECRET_KV_KEY, &wrapped),
            (SOLO_TEAM_IDENTITY, &marker),
        ])?;
        *keys = fresh;
        *profile = person;
        *updated = now_unix_ms();
        // The profile is derived from the committed key and rebuilt on startup on mismatch.
        if self.storage.save_user_identity(&StoredUserIdentity {
            user_id: profile.user_id,
            display_name: profile.display_name.clone(),
            avatar_seed: profile.avatar_seed,
            user_ed25519_pub: profile.user_ed25519_pub,
            updated_at_ms: *updated,
        }).is_err() {
            warn!("Could not cache the new Teams profile");
        }
        Ok(())
    }

    // Older builds reset the personal circle on revocation but retained the shared
    // Teams signer. Profile edits and clock skew are not evidence of a new signer.
    // A fresh installation also starts at epoch zero, but has no other known devices.
    pub(super) fn separate_legacy_team_profile(&self) -> Result<(), EngineError> {
        let guard = self.circle.write().expect("circle lock");
        if let Some(circle) = guard.as_ref() {
            self.reconcile_team_identity(circle)?;
        }
        Ok(())
    }

    // Called under the personal circle write lock, including immediately before
    // replacing a solo circle during pairing. Renames and Space changes can rebuild
    // the epoch-zero circle, so only the signer identifies a completed separation.
    pub(super) fn reconcile_team_identity(&self, circle: &CircleManager) -> Result<(), EngineError> {
        let saved = self.storage.read_config(SOLO_TEAM_IDENTITY)?;
        let pending = saved.as_deref() == Some(SEPARATION_PENDING);
        if !pending && (circle.current_epoch() != 0 || circle.active_members().len() != 1) {
            return Ok(());
        }
        let current = self.user_identity().user_id.to_hex();
        // Also recognize the previous "<circle>:<signer>" format.
        if saved.as_deref().and_then(|s| s.rsplit(':').next()) == Some(current.as_str()) {
            return Ok(());
        }
        if pending {
            if !self.team_circles.read().expect("team_circles lock").is_empty() {
                return Ok(());
            }
        } else if !self.storage.list_device_directory()?.iter().any(|d| d.device_id != self.device_id()) {
            return Ok(());
        }
        self.save_revoked_personal_circle(circle.snapshot())
    }

    fn may_sync_team_identity(&self) -> bool {
        self.storage.read_config(SOLO_TEAM_IDENTITY)
            .is_ok_and(|value| value.as_deref() != Some(SEPARATION_PENDING))
    }

    fn finish_pending_separation(&self) {
        if !self.may_sync_team_identity() && self.separate_legacy_team_profile().is_err() {
            warn!("Teams profile separation deferred until next use");
        }
    }

    /// Updates the local human display name for Team Circles, persists it, and syncs it across Personal Circle devices.
    pub async fn set_user_display_name(
        self: &Arc<Self>,
        display_name: String,
    ) -> Result<TeamUserProfile, EngineError> {
        let validated = validate_team_name(&display_name)?;
        self.separate_legacy_team_profile()?;
        let now = now_unix_ms();
        let profile = {
            let mut prof = self
                .team_runtime
                .user_profile
                .write()
                .expect("user profile lock");
            self.storage.save_user_identity(&StoredUserIdentity {
                user_id: prof.user_id,
                display_name: validated.clone(),
                avatar_seed: prof.avatar_seed,
                user_ed25519_pub: prof.user_ed25519_pub,
                updated_at_ms: now,
            })?;
            prof.display_name = validated;
            *self.team_runtime.user_updated_at_ms.write().expect("user ts lock") = now;
            prof.clone()
        };

        // Sync updated human identity across our own Personal Circle devices.
        let sync_msg = {
            let guard = self.circle.read().expect("circle lock");
            guard.as_ref().and_then(|c| {
                if c.key_status() == KeyStatus::Stale || !self.may_sync_team_identity() {
                    return None;
                }
                let keys = self.team_runtime.user_keys.read().expect("user keys lock");
                if keys.user_id() != profile.user_id {
                    return None;
                }
                seal_user_identity_sync(
                    &keys,
                    profile.display_name.clone(),
                    profile.avatar_seed,
                    c.epoch_secret_key(),
                    now,
                )
                .ok()
            })
        };
        if let Some(msg) = sync_msg {
            self.broadcast_wire_message(&msg, false).await;
        }
        let teams = self.team_circles.read().expect("team_circles lock").circle_ids();
        for tid in teams {
            let wanted = profile.clone();
            let result = self.commit_team_change(tid, move |mgr, me, now| {
                let current = mgr.find_device(&me.device_id()).map(|(user, _)| &user.profile);
                if current.is_none_or(|p| p.user_id != wanted.user_id || *p == wanted) {
                    return Ok(Vec::new());
                }
                mgr.update_user_profile(me, wanted, now)
                    .map(|ep| vec![TeamWireMessage::TeamEpochUpdate(ep)])
            }).await;
            if let Err(err) = result {
                warn!(team_circle_id = %tid, "Could not share the new display name with a team: {err}");
            }
        }
        self.refresh_team_mdns_advertisement();
        Ok(profile)
    }

    /// Syncs our wrapped `UserIdentityKeys` to a newly connected Personal Circle peer.
    pub(super) async fn sync_user_identity_to_personal_peer(self: &Arc<Self>, peer_id: DeviceId) {
        let sync_msg = {
            let guard = self.circle.read().expect("circle lock");
            guard.as_ref().and_then(|c| {
                if c.key_status() == KeyStatus::Stale || !c.is_active_member(&peer_id)
                    || !self.may_sync_team_identity() {
                    return None;
                }
                let keys = self.team_runtime.user_keys.read().expect("user keys lock");
                let prof = self
                    .team_runtime
                    .user_profile
                    .read()
                    .expect("user profile lock");
                let ts = *self
                    .team_runtime
                    .user_updated_at_ms
                    .read()
                    .expect("user ts lock");
                seal_user_identity_sync(
                    &keys,
                    prof.display_name.clone(),
                    prof.avatar_seed,
                    c.epoch_secret_key(),
                    ts,
                )
                .ok()
            })
        };
        if let Some(msg) = sync_msg {
            self.send_to_peer(peer_id, &msg).await;
        }
    }

    /// Handles an incoming `WireMessage::PersonalUserIdentitySync` on `/unisync/sync/1` ONLY.
    pub(super) fn handle_personal_user_identity_sync(&self, msg: &WireMessage) {
        let epoch_key = {
            let guard = self.circle.read().expect("circle lock");
            let Some(c) = guard.as_ref() else {
                return;
            };
            if c.key_status() == KeyStatus::Stale {
                return;
            }
            Zeroizing::new(*c.epoch_secret_key())
        };
        let Ok((incoming_keys, incoming_prof, incoming_ts)) =
            open_user_identity_sync(msg, &epoch_key)
        else {
            return;
        };

        // Check and install under the same locks as revocation and Team admission.
        let circle = self.circle.read().expect("circle lock");
        if !circle.as_ref().is_some_and(|c| c.key_status() == KeyStatus::Current
            && c.epoch_secret_key() == &*epoch_key) || !self.may_sync_team_identity()
        {
            return;
        }
        let teams = self.team_circles.read().expect("team_circles lock");
        let mut keys = self.team_runtime.user_keys.write().expect("user keys lock");
        let mut profile = self.team_runtime.user_profile.write().expect("user profile lock");
        let mut updated = self.team_runtime.user_updated_at_ms.write().expect("user ts lock");
        let cur_ts = *updated;
        let cur_uid = profile.user_id;

        // Adopt newer update, or deterministically converge when neither side has active teams yet.
        // A different signer would invalidate every existing Team device binding.
        let should_adopt = if incoming_prof.user_id == cur_uid {
            incoming_ts > cur_ts
        } else {
            teams.is_empty() && (incoming_ts > cur_ts || (incoming_ts == cur_ts && incoming_prof.user_id < cur_uid))
        };
        if !should_adopt {
            return;
        }
        let Ok(wrap_key) = hkdf_sha256_32(b"", self.identity.db_master_key(), LOCAL_USER_WRAP_INFO)
        else {
            return;
        };
        let wrap_key = Zeroizing::new(wrap_key);
        if persist_wrapped_user_keys(&self.storage, &wrap_key, &incoming_keys).is_err() {
            return;
        }
        let _ = self.storage.save_user_identity(&StoredUserIdentity {
            user_id: incoming_prof.user_id,
            display_name: incoming_prof.display_name.clone(),
            avatar_seed: incoming_prof.avatar_seed,
            user_ed25519_pub: incoming_prof.user_ed25519_pub,
            updated_at_ms: incoming_ts,
        });
        *keys = incoming_keys;
        *profile = incoming_prof;
        *updated = incoming_ts;
    }

    fn build_local_team_device_entry(&self, now_ms: u64) -> TeamDeviceEntry {
        let profile = self.local_profile();
        let binding = self
            .team_runtime
            .user_keys
            .read()
            .expect("user keys lock")
            .sign_device_binding(profile.device_id, &profile.ed25519_pub, now_ms);
        TeamDeviceEntry {
            profile,
            binding,
            added_at_ms: now_ms,
        }
    }

    // A receiver with no pending local work still needs to announce its
    // new port to senders that only know the addresses from admission.
    pub(super) fn reconnect_teams_after_port_change(self: &Arc<Self>) {
        let me = self.device_id();
        let port = self.local_quic_addr().port();
        let mut contacts = Vec::new();
        {
            let reg = self.team_circles.read().expect("team_circles lock");
            for tid in reg.circle_ids() {
                let Some(team) = reg.get(&tid) else { continue };
                let Some((_, local)) = team.find_device(&me) else { continue };
                if team.is_dissolved() || team.policy().expires_at_ms.is_some_and(|t| t <= now_unix_ms())
                    || local.profile.endpoints.iter().any(|ep| ep.port == port)
                {
                    continue;
                }
                for entry in team.active_devices() {
                    let peer = entry.profile.device_id;
                    if peer != me {
                        contacts.push((peer, tid));
                    }
                }
            }
        }
        if contacts.is_empty() {
            return;
        }
        let mut stop = self.shutdown_tx.subscribe();
        let engine = Arc::downgrade(self);
        tokio::spawn(async move {
            // A successful announcement only lasts for the lifetime of the
            // peer's route cache. Watch the connection without occupying a
            // dial permit, and announce again after the sender restarts.
            let slots = Arc::new(tokio::sync::Semaphore::new(4));
            let mut workers = tokio::task::JoinSet::new();
            for (peer, tid) in contacts {
                let slots = slots.clone();
                let engine = engine.clone();
                workers.spawn(async move {
                    let mut backoff = Duration::from_secs(1);
                    loop {
                        let Ok(permit) = slots.acquire().await else { return };
                        let Some(eng) = engine.upgrade() else { return };
                        if eng.connectivity.stopped.load(Ordering::Acquire) {
                            return;
                        }
                        let active = eng.team_circles.read().expect("team_circles lock")
                            .get(&tid).is_some_and(|team| {
                                !team.is_dissolved() && team.is_active_device(&me)
                                    && team.is_active_device(&peer)
                                    && team.policy().expires_at_ms.is_none_or(|t| t > now_unix_ms())
                            });
                        if !active {
                            return;
                        }
                        let result = eng.ensure_team_connected(peer, tid).await;
                        drop(eng);
                        drop(permit);
                        if let Ok(conn) = result {
                            conn.closed().await;
                            backoff = Duration::from_secs(1);
                        }
                        tokio::time::sleep(backoff).await;
                        backoff = (backoff * 2).min(Duration::from_secs(60));
                    }
                });
            }
            tokio::select! {
                _ = stop.recv() => (),
                _ = async { while workers.join_next().await.is_some() {} } => (),
            }
        });
    }

    // ── Team mDNS Background Lifecycle ──────────────────────────────────────────────────────────

    pub(super) fn start_team_mdns(self: &Arc<Self>) {
        self.arm_team_join_credentials();
        if !self.config.read().expect("cfg lock").enable_mdns {
            return;
        }
        let initial = self.current_team_mdns_records();
        match TeamMdnsDiscovery::start(
            self.quic.local_addr(),
            self.device_id(),
            self.team_circles.clone(),
            initial,
        ) {
            Ok((disc, mut rx)) => {
                *self.team_runtime.team_mdns.lock().expect("team mdns lock") = Some(disc);
                let eng = self.clone();
                let mut stop = self.shutdown_tx.subscribe();
                tokio::spawn(async move {
                    loop {
                        tokio::select! {
                            _ = stop.recv() => break,
                            ev = rx.recv() => {
                                let Some(ev) = ev else { break };
                                eng.handle_team_mdns_event(ev).await;
                            }
                        }
                    }
                });
            }
            Err(err) => debug!("Team mDNS unavailable: {err}"),
        }
    }

    pub(super) fn current_team_mdns_records(&self) -> Vec<super::team_mdns::TeamMdnsRecordSpec> {
        let reg = self.team_circles.read().expect("team_circles lock");
        let user_name = self
            .team_runtime
            .user_profile
            .read()
            .expect("user profile lock")
            .display_name
            .clone();
        build_team_mdns_records(&reg, self.device_id(), &user_name, now_unix_ms())
    }

    pub(super) fn refresh_team_mdns_advertisement(&self) {
        let records = self.current_team_mdns_records();
        if let Some(disc) = self
            .team_runtime
            .team_mdns
            .lock()
            .expect("team mdns lock")
            .as_mut()
        {
            let _ = disc.apply_records(records);
        }
    }

    async fn handle_team_mdns_event(self: &Arc<Self>, ev: TeamMdnsEvent) {
        match ev {
            TeamMdnsEvent::RoomDiscovered(room) => {
                self.team_runtime
                    .discovered_team_rooms
                    .write()
                    .expect("discovered team rooms lock")
                    .insert(room.team_circle_id, room);
                let _ = self.events.send(EngineEvent::TeamCirclesChanged);
            }
            TeamMdnsEvent::RoomRemoved(tid) => {
                self.team_runtime
                    .discovered_team_rooms
                    .write()
                    .expect("discovered team rooms lock")
                    .remove(&tid);
                let _ = self.events.send(EngineEvent::TeamCirclesChanged);
            }
            TeamMdnsEvent::PresenceResolved {
                team_circle_id,
                peer_device_id,
                endpoints,
            } => {
                let addrs: Vec<SocketAddr> = endpoints
                    .iter()
                    .filter_map(|e| {
                        e.ip.parse::<IpAddr>()
                            .ok()
                            .map(|ip| SocketAddr::new(ip, e.port))
                    })
                    .collect();
                if !addrs.is_empty() {
                    self.team_runtime
                        .team_peer_addrs
                        .lock()
                        .expect("team peer addrs lock")
                        .insert((peer_device_id, team_circle_id), addrs);
                }
                let _ = self.touch_team_member_last_seen(team_circle_id, peer_device_id, now_unix_ms());
                // Flush any queued offline dispatches targeting this newly visible teammate!
                let eng = self.clone();
                tokio::spawn(async move {
                    eng.flush_queued_team_dispatches_for(peer_device_id, team_circle_id)
                        .await;
                });
            }
        }
    }

    /// Returns currently discovered joinable LAN Team Circle rooms (`_unisync-team._tcp.local.`).
    pub fn list_discovered_team_rooms(&self) -> Vec<DiscoveredTeamRoom> {
        let mut rooms: Vec<DiscoveredTeamRoom> = self
            .team_runtime
            .discovered_team_rooms
            .read()
            .expect("discovered team rooms lock")
            .values()
            .cloned()
            .collect();
        rooms.sort_by_key(|a| std::cmp::Reverse(a.last_seen_ms));
        rooms
    }

    // Run before the final WAL checkpoint, after signalling the workers.
    // Serialize with staging and keep unsuccessful writes for a later
    // shutdown call if local storage is still unavailable.
    pub(super) fn flush_team_receipts_on_shutdown(&self) {
        // A handler that has decoded a completion must finish validation and
        // its first journal attempt before the last flush. No async waits.
        let _drained = self.team_runtime.receipt_handlers.write().expect("receipt handlers");
        let mut entries = self.team_runtime.unstaged_receipts.lock().expect("receipt queue");
        entries.retain(|&id, slot| {
            let Some((digest, verified_at)) = &slot.digest else { return false };
            if let Err(err) = self.storage.remember_team_receipt(id, digest, *verified_at) {
                warn!(%id, "Could not journal verified Team receipt on shutdown: {err}");
                return true;
            }
            false
        });
    }

    pub(super) fn shutdown_team_runtime(&self) {
        if let Some(disc) = self
            .team_runtime
            .team_mdns
            .lock()
            .expect("team mdns lock")
            .take()
        {
            disc.shutdown();
        }
        if let Ok(mut links) = self.team_runtime.team_links.try_write() {
            for (_, link) in links.drain() {
                link.conn.close(0u32.into(), b"shutdown");
            }
        }
    }

    pub(super) fn purge_expired_team_state(&self) {
        self.arm_team_join_credentials();
        let now = now_unix_ms();
        // Use the same lock order as staging. A receipt that has already
        // passed validation must survive a temporary journal failure. Only
        // dispatch TTL is deferred, never circle expiry or revocation.
        let summary = {
            let entries = self.team_runtime.unstaged_receipts.lock().expect("receipt queue");
            let protected: Vec<_> = entries.iter()
                .filter_map(|(id, slot)| slot.digest.map(|_| id.0))
                .collect();
            let Ok(summary) = self.storage.purge_team_data_preserving_receipts(now, &protected) else {
                return;
            };
            summary
        };
        if summary.expired_dispatches > 0 {
            self.prune_finished_outgoing();
        }
        if summary.purged_inbox_items > 0 || summary.expired_circles > 0 {
            self.request_team_file_cleanup();
        }
        self.release_finished_incoming(now);
        self.clean_up_team_files();
        if summary.expired_circles > 0 {
            let expired_ids: Vec<TeamCircleId> = {
                let mut reg = self.team_circles.write().expect("team_circles lock");
                let stale: Vec<TeamCircleId> = reg
                    .circle_ids()
                    .into_iter()
                    .filter(|tid| {
                        reg.get(tid).is_some_and(|m| {
                            m.is_dissolved()
                                || m.policy().expires_at_ms.is_some_and(|exp| exp <= now)
                        })
                    })
                    .collect();
                for tid in &stale {
                    reg.remove(tid);
                }
                stale
            };
            if !expired_ids.is_empty() {
                let mut codes = self
                    .team_runtime
                    .active_room_codes
                    .lock()
                    .expect("room codes lock");
                for tid in &expired_ids {
                    codes.remove(tid);
                }
                drop(codes);
                for &tid in &expired_ids {
                    self.discard_team_dispatches(tid);
                }
                self.finish_pending_separation();
                let team_runtime = self.team_runtime.clone();
                self.runtime.spawn(async move {
                    let mut links = team_runtime.team_links.write().await;
                    links.retain(|(_, tid), link| {
                        if expired_ids.contains(tid) {
                            link.conn.close(QUIC_ERR_UNTRUSTED_TEAM_PEER.into(), b"circle expired");
                            false
                        } else {
                            true
                        }
                    });
                });
                self.refresh_team_mdns_advertisement();
                let _ = self.events.send(EngineEvent::TeamCirclesChanged);
            }
        }
        if summary.purged_inbox_items > 0 {
            let _ = self.events.send(EngineEvent::TeamInboxChanged);
        }
    }

    // ── Team Circle Lifecycle APIs ──────────────────────────────────────────────────────────────

    /// Creates a new cryptographically isolated LAN Team Circle (epoch 0), persists it,
    /// arms its initial 6-digit Room Code + QR invite URI, refreshes Team mDNS, and returns its view.
    pub fn create_team_circle(
        &self,
        params: CreateTeamCircleParams,
    ) -> Result<TeamCircleView, EngineError> {
        let mgr = self.prepare_team_circle(params)?;
        let tid = mgr.team_circle_id();
        // Arm initial 6-digit Room Code + QR invite URI when circle is not Locked.
        let cred = self.mint_team_join_credential(&mgr, DEFAULT_TEAM_CREDENTIAL_TTL_SECS)?;
        self.install_new_team(mgr, None)?;
        if let Some(c) = cred {
            self.team_runtime.active_room_codes.lock().expect("room codes lock").insert(tid, c);
        }
        self.refresh_team_mdns_advertisement();
        let _ = self.events.send(EngineEvent::TeamCirclesChanged);

        self.build_team_circle_view(tid, &self.try_team_presence())
            .transpose()
            .ok_or_else(|| EngineError::State("created team circle missing".into()))?
    }

    // The signer may have changed during a join handshake or while constructing
    // a new circle. Hold the registry write lock until storage and memory agree.
    fn install_new_team(&self, mgr: TeamCircleManager, request: Option<Uuid>) -> Result<(), EngineError> {
        let mut reg = self.team_circles.write().expect("team_circles lock");
        let Some((user, device)) = mgr.find_device(&self.device_id()) else {
            return Err(TeamJoinError::UnexpectedMessage.into());
        };
        if user.profile.user_id != self.user_identity().user_id
            || device.profile.ed25519_pub != self.identity.ed25519_public_bytes()
            || mgr.is_dissolved() || reg.get(&mgr.team_circle_id()).is_some()
            || mgr.policy().expires_at_ms.is_some_and(|end| end <= now_unix_ms())
        {
            return Err(EngineError::State("Team membership changed. Please try again.".into()));
        }
        self.storage.install_team_snapshot(mgr.snapshot(), user.role, request)?;
        reg.insert(mgr);
        Ok(())
    }

    fn prepare_team_circle(
        &self,
        params: CreateTeamCircleParams,
    ) -> Result<TeamCircleManager, EngineError> {
        let now = now_unix_ms();
        let name = validate_team_name(&params.name)?;
        let monogram = match params.monogram.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(m) => validate_team_monogram(&m.to_ascii_uppercase())?,
            None => derive_team_monogram(&name),
        };
        let expires_at_ms = match params.ttl_mode {
            TeamTtlMode::EphemeralSession => Some(now.saturating_add(EPHEMERAL_SESSION_TTL_MS)),
            TeamTtlMode::Today => Some(now.saturating_add(TODAY_SESSION_TTL_MS)),
            TeamTtlMode::Persistent => None,
        };
        let policy = TeamCirclePolicy {
            name,
            monogram,
            ttl_mode: params.ttl_mode,
            expires_at_ms,
            join_policy: params.join_policy,
            lan_only: params.lan_only,
            allow_mesh_vpn: params.allow_mesh_vpn,
            allow_self_device_addition: true,
            stealth_mdns: params.stealth_mdns,
        };

        self.separate_legacy_team_profile()?;
        let user_keys = self
            .team_runtime
            .user_keys
            .read()
            .expect("user keys lock")
            .clone();
        let user_profile = self
            .team_runtime
            .user_profile
            .read()
            .expect("user profile lock")
            .clone();
        let device_profile = self.local_profile();

        let mgr = TeamCircleManager::create(
            &user_keys,
            user_profile,
            &self.identity,
            device_profile,
            policy,
            now,
        )?;
        Ok(mgr)
    }

    fn mint_team_join_credential(
        &self,
        mgr: &TeamCircleManager,
        ttl_secs: u64,
    ) -> Result<Option<ActiveTeamJoinCredential>, EngineError> {
        if mgr.is_dissolved() || mgr.policy().join_policy == TeamJoinPolicy::Locked {
            return Ok(None);
        }
        let Some((user, _)) = mgr.find_device(&self.device_id()) else {
            return Ok(None);
        };
        if !matches!(user.role, TeamRole::Host | TeamRole::CoHost) {
            return Ok(None);
        }
        let now = now_unix_ms();
        let expires_at_ms = now.saturating_add(ttl_secs.saturating_mul(1_000));
        let room_code = generate_team_room_code();
        let local_prof = self.local_profile();
        let (qr_payload, qr_uri) = create_team_qr_invite(
            mgr,
            self.device_id(),
            user.profile.display_name.clone(),
            local_prof.endpoints,
            expires_at_ms,
        )?;
        Ok(Some(ActiveTeamJoinCredential {
            room_code,
            qr_secret: qr_payload.pake_secret,
            qr_uri,
            expires_at_ms,
        }))
    }

    /// Rotates the active 6-digit Room Code & QR invite URI for a Team Circle (Host/CoHost only).
    pub fn rotate_team_join_credentials(
        &self,
        team_circle_id: TeamCircleId,
        ttl_secs: u64,
    ) -> Result<(String, String), EngineError> {
        let cred = {
            let reg = self.team_circles.read().expect("team_circles lock");
            let mgr = reg
                .get(&team_circle_id)
                .ok_or_else(|| EngineError::State("team circle not found".into()))?;
            self.mint_team_join_credential(mgr, ttl_secs)?
                .ok_or_else(|| {
                    EngineError::TeamJoin(TeamJoinError::JoinPolicyRejected)
                })?
        };
        let out = (cred.room_code.clone(), cred.qr_uri.clone());
        self.team_runtime
            .active_room_codes
            .lock()
            .expect("room codes lock")
            .insert(team_circle_id, cred);
        let _ = self.events.send(EngineEvent::TeamCirclesChanged);
        Ok(out)
    }

    /// Keeps one usable code and invitation for every team this device may
    /// admit people to. Listing teams only reads them.
    fn arm_team_join_credentials(&self) {
        let deadline = now_unix_ms().saturating_add(TEAM_CREDENTIAL_RENEW_MS);
        let due: Vec<TeamCircleManager> = {
            let reg = self.team_circles.read().expect("team_circles lock");
            let mut codes = self.team_runtime.active_room_codes.lock().expect("room codes lock");
            codes.retain(|tid, _| reg.get(tid).is_some_and(|mgr| {
                mgr.policy().join_policy != TeamJoinPolicy::Locked
                    && self.can_approve_team_join(mgr, now_unix_ms())
            }));
            reg.iter()
                .filter(|(tid, mgr)| {
                    mgr.policy().join_policy != TeamJoinPolicy::Locked
                        && self.can_approve_team_join(mgr, now_unix_ms())
                        && codes.get(tid).is_none_or(|c| c.expires_at_ms <= deadline)
                })
                .map(|(_, mgr)| mgr.clone())
                .collect()
        };
        for mgr in &due {
            match self.mint_team_join_credential(mgr, DEFAULT_TEAM_CREDENTIAL_TTL_SECS) {
                Ok(Some(fresh)) => {
                    self.team_runtime.active_room_codes.lock().expect("room codes lock")
                        .insert(mgr.team_circle_id(), fresh);
                    let _ = self.events.send(EngineEvent::TeamCirclesChanged);
                }
                Ok(None) => {}
                Err(err) => warn!("Could not prepare a Team join code: {err}"),
            }
        }
    }

    /// Ends every code and invitation that was handed out for a team.
    fn withdraw_team_join_credential(&self, team: TeamCircleId) {
        self.team_runtime.active_room_codes.lock().expect("room codes lock").remove(&team);
    }

    /// Signs, saves and announces one membership or settings change.
    async fn commit_team_change(
        self: &Arc<Self>,
        team_circle_id: TeamCircleId,
        change: impl FnOnce(&mut TeamCircleManager, &DeviceIdentity, u64)
            -> Result<Vec<TeamWireMessage>, TeamCircleError> + Send,
    ) -> Result<(), EngineError> {
        let (messages, peers) = {
            let mut reg = self.team_circles.write().expect("team_circles lock");
            let mgr = reg
                .get_mut(&team_circle_id)
                .ok_or_else(|| EngineError::State("team circle not found".into()))?;
            let mut next = mgr.clone();
            let messages = change(&mut next, &self.identity, now_unix_ms())?;
            if messages.is_empty() {
                return Ok(());
            }
            let role = next.role_of_device(&self.device_id()).unwrap_or(TeamRole::Member);
            self.storage.save_team_circle_snapshot(next.snapshot(), role)?;
            let peers = self.other_team_devices(&next);
            *mgr = next;
            (messages, peers)
        };
        self.arm_team_join_credentials();
        self.team_runtime.roster_changed.send_replace(());
        self.refresh_team_mdns_advertisement();
        let _ = self.events.send(EngineEvent::TeamCirclesChanged);
        self.broadcast_team_messages(peers, team_circle_id, messages).await;
        Ok(())
    }

    fn other_team_devices(&self, mgr: &TeamCircleManager) -> Vec<DeviceId> {
        mgr.active_devices()
            .into_iter()
            .map(|d| d.profile.device_id)
            .filter(|&d| d != self.device_id())
            .collect()
    }

    /// Renames, locks or otherwise reconfigures a team.
    pub async fn update_team_policy(
        self: &Arc<Self>,
        team_circle_id: TeamCircleId,
        change: TeamPolicyChange,
    ) -> Result<(), EngineError> {
        let name = change.name.as_deref().map(validate_team_name).transpose()?;
        self.commit_team_change(team_circle_id, move |mgr, me, now| {
            let mut policy = mgr.policy().clone();
            if let Some(name) = name {
                if name != policy.name {
                    policy.monogram = derive_team_monogram(&name);
                    policy.name = name;
                }
            }
            policy.join_policy = change.join_policy.unwrap_or(policy.join_policy);
            policy.lan_only = change.lan_only.unwrap_or(policy.lan_only);
            policy.allow_mesh_vpn = change.allow_mesh_vpn.unwrap_or(policy.allow_mesh_vpn);
            policy.allow_self_device_addition =
                change.allow_self_device_addition.unwrap_or(policy.allow_self_device_addition);
            policy.stealth_mdns = change.stealth_mdns.unwrap_or(policy.stealth_mdns);
            if &policy == mgr.policy() {
                return Ok(Vec::new());
            }
            mgr.update_policy(me, policy, now).map(|ep| vec![TeamWireMessage::TeamEpochUpdate(ep)])
        }).await
    }

    /// Makes a teammate a CoHost or an ordinary member again (Host only).
    pub async fn set_team_member_role(
        self: &Arc<Self>,
        team_circle_id: TeamCircleId,
        user_id: UserId,
        role: TeamRole,
    ) -> Result<(), EngineError> {
        self.commit_team_change(team_circle_id, move |mgr, me, now| {
            if mgr.role_of_user(&user_id) == Some(role) {
                return Ok(Vec::new());
            }
            mgr.set_role(me, user_id, role, now).map(|ep| vec![TeamWireMessage::TeamEpochUpdate(ep)])
        }).await
    }

    /// Hands the team to another member. The former Host becomes a CoHost.
    pub async fn transfer_team_host(
        self: &Arc<Self>,
        team_circle_id: TeamCircleId,
        new_host: UserId,
    ) -> Result<(), EngineError> {
        self.commit_team_change(team_circle_id, move |mgr, me, now| {
            mgr.transfer_host(me, new_host, now).map(|ep| vec![TeamWireMessage::TeamEpochUpdate(ep)])
        }).await
    }

    /// Replaces the shared team key (Host or CoHost).
    pub async fn rotate_team_key(
        self: &Arc<Self>,
        team_circle_id: TeamCircleId,
    ) -> Result<(), EngineError> {
        self.commit_team_change(team_circle_id, |mgr, me, now| {
            mgr.rotate_key(me, "rotated by host", now).map(|(ep, grant)| {
                vec![TeamWireMessage::TeamEpochUpdate(ep), TeamWireMessage::TeamKeyGrant(grant)]
            })
        }).await
    }

    /// Teammates see the device name from the signed roster. Publish a rename
    /// once per team; an unchanged name costs only this comparison.
    async fn publish_renamed_team_device(self: &Arc<Self>) {
        let wanted = self.local_profile().device_name;
        let me = self.device_id();
        let stale: Vec<TeamCircleId> = {
            let reg = self.team_circles.read().expect("team_circles lock");
            reg.iter()
                .filter(|(_, mgr)| mgr.find_device(&me).is_some_and(|(_, d)| d.profile.device_name != wanted))
                .map(|(tid, _)| *tid)
                .collect()
        };
        for tid in stale {
            let entry = self.build_local_team_device_entry(now_unix_ms());
            let result = self.commit_team_change(tid, move |mgr, me, now| {
                let Some((user, old)) = mgr.find_device(&me.device_id()) else { return Ok(Vec::new()) };
                if user.profile.user_id != entry.binding.user_id {
                    return Ok(Vec::new());
                }
                let mut entry = entry;
                entry.added_at_ms = old.added_at_ms;
                mgr.update_device_profile(me, entry, now)
                    .map(|ep| vec![TeamWireMessage::TeamEpochUpdate(ep)])
            }).await;
            if let Err(err) = result {
                debug!(team_circle_id = %tid, "Could not share the new device name with a team: {err}");
            }
        }
    }

    fn can_approve_team_join(&self, circle: &TeamCircleManager, now: u64) -> bool {
        !circle.is_dissolved()
            && circle.policy().expires_at_ms.is_none_or(|exp| exp > now)
            && circle.find_device(&self.device_id()).is_some_and(|(member, _)| {
                matches!(member.role, TeamRole::Host | TeamRole::CoHost)
            })
    }

    /// Both sides need to recover the verification prompt after the app resumes.
    pub fn pending_team_nearby_joins(&self) -> Vec<TeamNearbyJoinPrompt> {
        let now = now_unix_ms();
        let mut prompts: Vec<_> = self.team_runtime
            .pending_nearby_joins
            .lock()
            .expect("pending nearby joins lock")
            .values()
            // A failed, too-late cancellation consumes the sender while
            // installation is still running. Keep tracking the outgoing
            // request until its task publishes the result and removes it.
            .filter(|p| !p.prompt.incoming || p.response.is_some())
            .map(|pending| pending.prompt.clone())
            .collect();
        let circles = self.team_circles.read().expect("team_circles lock");
        prompts.retain(|p| {
            // The outgoing task owns its timeout. An approval received at the
            // deadline may still be committing when the wall clock advances.
            !p.incoming || (now.saturating_sub(p.requested_at_ms) < TEAM_NEARBY_APPROVAL_WINDOW.as_millis() as u64
                && (p.team_circle_id == HOST_CHOOSES || circles.get(&p.team_circle_id)
                    .is_some_and(|circle| self.can_approve_team_join(circle, now))))
        });
        prompts
    }

    /// Lists all active, non-expired Team Circles with live member presence, roles, room codes,
    /// and pending Nearby Host Approval join requests.
    pub fn list_team_circles(&self) -> Result<Vec<TeamCircleView>, EngineError> {
        self.list_teams_with_presence(&self.try_team_presence())
    }

    fn try_team_presence(&self) -> TeamPresence {
        self.team_runtime.team_links.try_read()
            .map(|links| snapshot_team_presence(&links)).unwrap_or_default()
    }

    /// Dispatch must not turn a contended link update into an offline verdict.
    /// Release the async read lock before loading the roster from storage.
    pub async fn list_dispatch_teams(self: &Arc<Self>) -> Result<Vec<TeamCircleView>, EngineError> {
        let presence = {
            let links = self.team_runtime.team_links.read().await;
            snapshot_team_presence(&links)
        };
        let engine = self.clone();
        tokio::task::spawn_blocking(move || engine.list_teams_with_presence(&presence))
            .await.map_err(|_| EngineError::State("Team roster lookup interrupted".into()))?
    }

    fn list_teams_with_presence(&self, presence: &TeamPresence) -> Result<Vec<TeamCircleView>, EngineError> {
        let now = now_unix_ms();
        let rows = self.storage.list_team_circles(true)?;
        let mut views = Vec::new();
        for row in rows {
            if row.expires_at_ms.is_some_and(|exp| exp <= now) {
                continue;
            }
            if let Some(view) = self.build_team_circle_view_from(row, presence)? {
                views.push(view);
            }
        }
        Ok(views)
    }

    fn build_team_circle_view(
        &self,
        team_circle_id: TeamCircleId,
        presence: &TeamPresence,
    ) -> Result<Option<TeamCircleView>, EngineError> {
        let row = self
            .storage
            .list_team_circles(false)?
            .into_iter()
            .find(|r| r.team_circle_id == team_circle_id);
        match row {
            Some(row) => self.build_team_circle_view_from(row, presence),
            None => Ok(None),
        }
    }

    fn build_team_circle_view_from(
        &self,
        stored_row: crate::team_storage::TeamCircleRecord,
        presence: &TeamPresence,
    ) -> Result<Option<TeamCircleView>, EngineError> {
        let team_circle_id = stored_row.team_circle_id;
        let stored_devices: HashMap<DeviceId, crate::team_storage::TeamMemberDeviceRow> = self
            .storage
            .list_team_member_devices(team_circle_id)?
            .into_iter()
            .map(|r| (r.device_id, r))
            .collect();

        let self_dev_id = self.device_id();
        let self_user_id = self
            .team_runtime
            .user_profile
            .read()
            .expect("user profile lock")
            .user_id;

        let pending_join_requests: Vec<TeamNearbyJoinPrompt> = self
            .pending_team_nearby_joins()
            .into_iter()
            .filter(|p| p.team_circle_id == team_circle_id && p.incoming)
            .collect();

        let reg = self.team_circles.read().expect("team_circles lock");
        let Some(mgr) = reg.get(&team_circle_id) else {
            return Ok(None);
        };
        let policy = mgr.policy();
        let local_role = mgr.role_of_device(&self_dev_id).unwrap_or(stored_row.local_role);

        let mut members = Vec::with_capacity(mgr.active_users().len());
        let mut online_member_count = 0usize;
        let mut online_device_count = 0usize;

        for (user_idx, user_entry) in mgr.active_users().iter().enumerate() {
            let color_slot = TEAM_ASSIGNMENT_SLOTS[user_idx % TEAM_ASSIGNMENT_SLOTS.len()];
            let is_self_user = user_entry.profile.user_id == self_user_id;
            let mut auto_accept_sender = false;
            let mut dev_views = Vec::with_capacity(user_entry.devices.len());
            let mut user_any_online = false;

            for dev in &user_entry.devices {
                let is_self_dev = dev.profile.device_id == self_dev_id;
                let link_latency = presence.get(&(dev.profile.device_id, team_circle_id)).copied();
                let online = is_self_dev || link_latency.is_some();
                if online {
                    user_any_online = true;
                    online_device_count += 1;
                }
                if let Some(row) = stored_devices.get(&dev.profile.device_id) {
                    if row.auto_accept_sender {
                        auto_accept_sender = true;
                    }
                }
                dev_views.push(TeamMemberDeviceView {
                    device_id: dev.profile.device_id,
                    device_name: dev.profile.device_name.clone(),
                    platform: dev.profile.platform,
                    online,
                    latency_ms: if is_self_dev {
                        Some(0.0)
                    } else {
                        link_latency.flatten()
                    },
                    color_slot,
                    is_self: is_self_dev,
                });
            }
            if user_any_online {
                online_member_count += 1;
            }
            members.push(TeamMemberUserView {
                user_id: user_entry.profile.user_id,
                display_name: user_entry.profile.display_name.clone(),
                initials: compute_initials(&user_entry.profile.display_name),
                fingerprint_short: short_fingerprint(user_entry.profile.user_id),
                avatar_seed: user_entry.profile.avatar_seed,
                role: user_entry.role,
                color_slot,
                is_self: is_self_user,
                auto_accept_sender,
                devices: dev_views,
            });
        }

        let now = now_unix_ms();
        let (room_code, qr_uri) = self
            .team_runtime
            .active_room_codes
            .lock()
            .expect("room codes lock")
            .get(&team_circle_id)
            .filter(|c| c.expires_at_ms > now)
            .map(|c| (c.room_code.clone(), c.qr_uri.clone()))
            .unzip();

        let status = if mgr.is_dissolved() {
            TeamCircleStatus::Dissolved
        } else {
            stored_row.status
        };
        let created_at_ms = stored_row.created_at_ms;

        Ok(Some(TeamCircleView {
            team_circle_id,
            name: policy.name.clone(),
            monogram: policy.monogram.clone(),
            local_role,
            ttl_mode: policy.ttl_mode,
            expires_at_ms: policy.expires_at_ms,
            join_policy: policy.join_policy,
            lan_only: policy.lan_only,
            allow_mesh_vpn: policy.allow_mesh_vpn,
            allow_self_device_addition: policy.allow_self_device_addition,
            stealth_mdns: policy.stealth_mdns,
            auto_accept_policy: stored_row.auto_accept_policy,
            room_code,
            qr_uri,
            epoch: mgr.current_epoch(),
            status,
            members,
            pending_join_requests,
            online_member_count,
            online_device_count,
            created_at_ms,
        }))
    }

    /// Updates this device's local auto-accept policy for incoming dispatches in `team_circle_id`.
    pub fn set_team_auto_accept_policy(
        &self,
        team_circle_id: TeamCircleId,
        policy: TeamAutoAcceptPolicy,
    ) -> Result<(), EngineError> {
        self.storage
            .set_team_auto_accept_policy(team_circle_id, policy, now_unix_ms())?;
        let _ = self.events.send(EngineEvent::TeamCirclesChanged);
        Ok(())
    }

    fn team_join_address(&self, addr: &SocketAddr) -> bool {
        if addr.port() == 0 || !self.dialable(addr) {
            return false;
        }
        let ip = addr.ip().to_canonical();
        if ip.is_loopback() {
            return self.local_quic_addr().ip().is_loopback();
        }
        match ip {
            IpAddr::V4(v4) => v4.is_private() || v4.is_link_local()
                || super::connectivity::route_tier(ip) == TransportTier::MeshVpn,
            IpAddr::V6(v6) => v6.is_unique_local()
                || (v6.is_unicast_link_local()
                    && matches!(addr, SocketAddr::V6(addr) if addr.scope_id() != 0)),
        }
    }

    /// Joins a LAN Team Circle using either a `unisync://team/v1/...` QR invite URI or a 6-digit Room Code
    /// (locating the Host via `_unisync-team._tcp.local.` discovered rooms).
    pub async fn join_team_circle_code(
        self: &Arc<Self>,
        code_or_qr: &str,
    ) -> Result<TeamCircleView, EngineError> {
        let trimmed = code_or_qr.trim();
        if trimmed.starts_with(TEAM_QR_URI_PREFIX) {
            return self.join_team_circle_qr(trimmed).await;
        }
        let code = sanitize_room_code_digits(trimmed).ok_or_else(|| {
            EngineError::State(
                "Enter a 6-digit Team room code or paste a unisync://team/v1/... QR invite".into(),
            )
        })?;
        let rooms = self.list_discovered_team_rooms();
        let mut last_err = None;
        for room in rooms {
            if room.join_policy == TeamJoinPolicy::Locked {
                continue;
            }
            for ep in &room.endpoints {
                let Ok(ip) = ep.ip.parse::<IpAddr>() else {
                    continue;
                };
                let addr = SocketAddr::new(ip, ep.port);
                if !self.team_join_address(&addr) {
                    continue;
                }
                match self
                    .join_team_circle_room_code(room.team_circle_id, addr, &code)
                    .await
                {
                    Ok(view) => return Ok(view),
                    Err(e) => last_err = Some(e),
                }
            }
        }
        Err(last_err.unwrap_or_else(|| {
            EngineError::State("No joinable LAN Team Circle found for that room code".into())
        }))
    }

    /// Joins a LAN Team Circle via a `unisync://team/v1/...` QR invite URI over `/unisync/team/join/1`.
    pub async fn join_team_circle_qr(
        self: &Arc<Self>,
        qr_uri: &str,
    ) -> Result<TeamCircleView, EngineError> {
        let payload = parse_team_qr_invite_at(qr_uri.trim(), now_unix_ms())?;
        let mut addrs: Vec<SocketAddr> = payload
            .endpoints
            .iter()
            .filter_map(|e| {
                e.ip.parse::<IpAddr>()
                    .ok()
                    .map(|ip| SocketAddr::new(ip, e.port))
            })
            .filter(|addr| self.team_join_address(addr))
            .collect();
        if let Some(room) = self
            .team_runtime
            .discovered_team_rooms
            .read()
            .expect("discovered team rooms lock")
            .get(&payload.team_circle_id)
            .cloned()
        {
            for ep in room.endpoints {
                if let Ok(ip) = ep.ip.parse::<IpAddr>() {
                    let addr = SocketAddr::new(ip, ep.port);
                    if self.team_join_address(&addr) && !addrs.contains(&addr) {
                        addrs.push(addr);
                    }
                }
            }
        }
        if addrs.is_empty() {
            return Err(EngineError::State(
                "No reachable LAN endpoint in Team Circle QR invite".into(),
            ));
        }
        let mut last_err = None;
        for addr in addrs {
            match self
                .run_team_spake2_join(
                    payload.team_circle_id,
                    addr,
                    TeamJoinMode::QrSecret,
                    &payload.pake_secret,
                )
                .await
            {
                Ok(view) => return Ok(view),
                Err(err) => {
                    let retryable = matches!(err, EngineError::Network(_) | EngineError::Io(_));
                    last_err = Some(err);
                    if !retryable {
                        break;
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(|| EngineError::State("Failed to join Team Circle".into())))
    }

    /// Joins a specific Team Circle at `host_addr` using a 6-digit Room Code over `/unisync/team/join/1`.
    pub async fn join_team_circle_room_code(
        self: &Arc<Self>,
        team_circle_id: TeamCircleId,
        host_addr: SocketAddr,
        room_code: &str,
    ) -> Result<TeamCircleView, EngineError> {
        let code = sanitize_room_code_digits(room_code)
            .ok_or_else(|| EngineError::State("Room code must be 6 digits".into()))?;
        self.run_team_spake2_join(
            team_circle_id,
            host_addr,
            TeamJoinMode::RoomCode6,
            code.as_bytes(),
        )
        .await
    }

    async fn run_team_spake2_join(
        self: &Arc<Self>,
        team_circle_id: TeamCircleId,
        host_addr: SocketAddr,
        mode: TeamJoinMode,
        secret_bytes: &[u8],
    ) -> Result<TeamCircleView, EngineError> {
        if !self.team_join_address(&host_addr) {
            return Err(EngineError::State("Invalid Team host address".into()));
        }
        self.separate_legacy_team_profile()?;
        let now = now_unix_ms();
        let user_keys = self
            .team_runtime
            .user_keys
            .read()
            .expect("user keys lock")
            .clone();
        let user_profile = self
            .team_runtime
            .user_profile
            .read()
            .expect("user profile lock")
            .clone();
        let (mut joiner, intent) = TeamJoinerSession::start(
            team_circle_id,
            mode,
            secret_bytes,
            &user_keys,
            user_profile,
            self.identity.clone(),
            self.local_profile(),
            now,
        )?;

        let conn = timeout(TEAM_HANDSHAKE_TIMEOUT, self.quic.connect_team_join(host_addr))
            .await
            .map_err(|_| NetworkError::Quic("team join connect timed out".into()))??;
        let (mut send, mut recv) = timeout(TEAM_HANDSHAKE_TIMEOUT, conn.open_bi())
            .await
            .map_err(|_| NetworkError::Quic("team join open_bi timed out".into()))?
            .map_err(|e| NetworkError::Quic(e.to_string()))?;

        write_team_wire_message(&mut send, &intent).await?;
        let offer = match timeout(TEAM_HANDSHAKE_TIMEOUT, read_team_wire_message(&mut recv))
            .await
            .map_err(|_| NetworkError::Quic("team join offer timed out".into()))??
        {
            Some(TeamWireMessage::TeamJoinCancel { reason, .. }) => {
                return Err(TeamJoinError::Spake2(reason).into());
            }
            Some(msg @ TeamWireMessage::TeamJoinOffer { .. }) => msg,
            Some(_) => return Err(TeamJoinError::UnexpectedMessage.into()),
            None => return Err(NetworkError::Quic("team join closed before offer".into()).into()),
        };

        let (proof, _motif) = joiner.handle_offer(&offer)?;
        write_team_wire_message(&mut send, &proof).await?;

        let commit = match timeout(TEAM_HANDSHAKE_TIMEOUT, read_team_wire_message(&mut recv))
            .await
            .map_err(|_| NetworkError::Quic("team join commit timed out".into()))??
        {
            Some(TeamWireMessage::TeamJoinCancel { reason, .. }) => {
                return Err(TeamJoinError::Spake2(reason).into());
            }
            Some(msg @ TeamWireMessage::TeamJoinCommit { .. }) => msg,
            Some(_) => return Err(TeamJoinError::UnexpectedMessage.into()),
            None => return Err(NetworkError::Quic("team join closed before commit".into()).into()),
        };
        let _ = send.finish();

        let snapshot = joiner.handle_commit(&commit)?;
        let host_dev_id = joiner.host_device_profile().map(|d| d.device_id);
        self.install_joined_team_snapshot(snapshot, host_dev_id, Some(host_addr), None)
            .await
    }

    async fn install_joined_team_snapshot(
        self: &Arc<Self>,
        snapshot: TeamCircleSnapshot,
        host_device_id: Option<DeviceId>,
        host_addr: Option<SocketAddr>,
        request: Option<Uuid>,
    ) -> Result<TeamCircleView, EngineError> {
        let mgr = TeamCircleManager::from_snapshot(snapshot)?;
        let tid = mgr.team_circle_id();
        self.install_new_team(mgr, request)?;
        if let (Some(host_id), Some(addr)) = (host_device_id, host_addr) {
            self.team_runtime
                .team_peer_addrs
                .lock()
                .expect("team peer addrs lock")
                .entry((host_id, tid))
                .or_default()
                .insert(0, addr);
            let _ = timeout(
                Duration::from_secs(3),
                self.ensure_team_connected(host_id, tid),
            )
            .await;
        }
        self.refresh_team_mdns_advertisement();
        let _ = self.events.send(EngineEvent::TeamCirclesChanged);

        self.build_team_circle_view(tid, &self.try_team_presence())?
            .ok_or_else(|| EngineError::State("joined team circle missing".into()))
    }

    /// Only an installed, still-active membership can complete a pending request.
    pub fn last_joined_team_request(&self) -> Option<(Uuid, TeamCircleId)> {
        let value = self.storage.read_config("team/last_join").ok()??;
        let (request, team) = value.split_once(':')?;
        let tid = TeamCircleId::from_hex(team).ok()?;
        let reg = self.team_circles.read().expect("team_circles lock");
        let mgr = reg.get(&tid)?;
        if !mgr.is_active_device(&self.device_id()) || mgr.is_dissolved()
            || mgr.policy().expires_at_ms.is_some_and(|end| end <= now_unix_ms())
        {
            return None;
        }
        Some((Uuid::parse_str(request).ok()?, tid))
    }

    /// Candidates for a device-addressed request. Keep the address selection
    /// and personal membership checks inside the engine.
    pub fn nearby_team_hosts(&self) -> Vec<crate::network::DiscoveredPeer> {
        let personal = self.active_members();
        let mut hosts: Vec<_> = self.discovered_peers().into_iter()
            .filter(|peer| peer.device_id != self.device_id()
                && !personal.iter().any(|d| d.device_id == peer.device_id)
                && unisync_protocol::is_valid_wire_device_name(&peer.device_name)
                && peer.endpoints.iter().take(12).any(|ep|
                    ep.ip.parse().is_ok_and(|ip| self.nearby_team_address(SocketAddr::new(ip, ep.port)))))
            .collect();
        hosts.sort_by_key(|p| (p.device_name.to_lowercase(), p.device_id));
        hosts
    }

    fn nearby_team_address(&self, addr: SocketAddr) -> bool {
        self.team_join_address(&addr)
            && is_team_peer_addr_allowed(addr.ip(), self.local_quic_addr(), true, false)
    }

    /// Ask a specific nearby device to choose a Team. Discovery does not
    /// authorize anything. Pin the selected device before sending our profile.
    pub async fn ask_to_join_team(
        self: &Arc<Self>,
        host: DeviceId,
    ) -> Result<TeamNearbyJoinPrompt, EngineError> {
        let peer = self.discovered_peers().into_iter().find(|p| p.device_id == host)
            .ok_or_else(|| EngineError::State("Device is no longer nearby".into()))?;
        let mut attempts = tokio::task::JoinSet::new();
        for ep in peer.endpoints.iter().take(12) {
            let Ok(ip) = ep.ip.parse() else { continue };
            let addr = SocketAddr::new(ip, ep.port);
            if !self.nearby_team_address(addr) {
                continue;
            }
            let engine = self.clone();
            attempts.spawn(async move {
                let conn = timeout(TEAM_HANDSHAKE_TIMEOUT, engine.quic.connect_team_nearby(addr))
                    .await.ok()?.ok()?;
                let (_, id) = QuicTransport::peer_identity_from_connection(&conn)?;
                (id == host).then_some((addr, conn))
            });
        }
        while let Some(result) = attempts.join_next().await {
            if let Ok(Some((addr, conn))) = result {
                attempts.abort_all();
                return self.begin_team_nearby_join(HOST_CHOOSES, addr, conn).await;
            }
        }
        Err(EngineError::State("Could not reach this device. Try a Team invite instead.".into()))
    }

    /// Initiates a LAN-only Nearby Host Approval join request over `/unisync/team/nearby/1`.
    /// Returns immediately once the Host replies `TeamNearbyWaiting` with the matching 6-digit SAS
    /// and 4-tile colorblind-safe [`VisualVerificationMotif`]; a background task completes admission
    /// once the Host calls [`Self::respond_team_nearby_join`].
    pub async fn request_team_nearby_join(
        self: &Arc<Self>,
        team_circle_id: TeamCircleId,
        host_addr: Option<SocketAddr>,
    ) -> Result<TeamNearbyJoinPrompt, EngineError> {
        let target_addr = match host_addr {
            Some(addr) => addr,
            None => self
                .team_runtime
                .discovered_team_rooms
                .read()
                .expect("discovered team rooms lock")
                .get(&team_circle_id)
                .and_then(|r| {
                    r.endpoints.iter().find_map(|e| {
                        let ip = e.ip.parse::<IpAddr>().ok()?;
                        let sock = SocketAddr::new(ip, e.port);
                        self.team_join_address(&sock).then_some(sock)
                    })
                })
                .ok_or_else(|| {
                    EngineError::State("No nearby Host endpoint found for this Team Circle".into())
                })?,
        };

        if !self.team_join_address(&target_addr) {
            return Err(EngineError::State("Invalid nearby Team address".into()));
        }
        let conn = timeout(
            TEAM_HANDSHAKE_TIMEOUT,
            self.quic.connect_team_nearby(target_addr),
        )
        .await
        .map_err(|_| NetworkError::Quic("nearby team join connect timed out".into()))??;
        self.begin_team_nearby_join(team_circle_id, target_addr, conn).await
    }

    async fn begin_team_nearby_join(
        self: &Arc<Self>,
        team_circle_id: TeamCircleId,
        target_addr: SocketAddr,
        conn: quinn::Connection,
    ) -> Result<TeamNearbyJoinPrompt, EngineError> {
        let (mut send, mut recv) = timeout(TEAM_HANDSHAKE_TIMEOUT, conn.open_bi())
            .await
            .map_err(|_| NetworkError::Quic("nearby team join open_bi timed out".into()))?
            .map_err(|e| NetworkError::Quic(e.to_string()))?;

        self.separate_legacy_team_profile()?;
        let now = now_unix_ms();
        let user_profile = self.user_identity();
        let device = self.build_local_team_device_entry(now);
        write_team_wire_message(
            &mut send,
            &TeamWireMessage::TeamNearbyJoinRequest {
                team_circle_id,
                user_profile: user_profile.clone(),
                device: device.clone(),
            },
        )
        .await?;

        let host_device = match timeout(TEAM_HANDSHAKE_TIMEOUT, read_team_wire_message(&mut recv))
            .await
            .map_err(|_| NetworkError::Quic("nearby team join waiting timed out".into()))??
        {
            Some(TeamWireMessage::TeamNearbyWaiting {
                team_circle_id: resp_tid,
                host_device,
                ..
            }) if resp_tid == team_circle_id => host_device,
            Some(TeamWireMessage::TeamNearbyRejected(reason)) => {
                return Err(EngineError::State(reason));
            }
            Some(_) => return Err(TeamJoinError::UnexpectedMessage.into()),
            None => {
                return Err(NetworkError::Quic("nearby team join closed before waiting".into()).into());
            }
        };

        if QuicTransport::peer_identity_from_connection(&conn)
            != Some((host_device.ed25519_pub, host_device.device_id))
        {
            return Err(TeamJoinError::UnexpectedMessage.into());
        }
        let ekm = QuicTransport::export_team_nearby_ekm(&conn, team_circle_id)?;
        let motif = derive_visual_verification_motif(&ekm);
        let request_id = Uuid::now_v7();
        let prompt = TeamNearbyJoinPrompt {
            request_id,
            peer_device_id: host_device.device_id,
            team_circle_id,
            user_id: user_profile.user_id,
            display_name: user_profile.display_name,
            device_name: host_device.device_name.clone(),
            platform: host_device.platform,
            verification_code: motif.sas_display.clone(),
            motif_seed: hex::encode(ekm),
            motif,
            requested_at_ms: now,
            incoming: false,
        };

        let (cancel_tx, mut cancel_rx) = oneshot::channel();
        self.team_runtime
            .pending_nearby_joins
            .lock()
            .expect("pending nearby joins lock")
            .insert(
                request_id,
                PendingTeamNearbyJoin {
                    prompt: prompt.clone(),
                    response: Some(cancel_tx),
                },
            );
        let _ = self.events.send(EngineEvent::TeamNearbyJoinChanged);

        // Background task awaits Host approval and installs the signed TeamCircleSnapshot.
        let eng = self.clone();
        let host_dev_id = host_device.device_id;
        tokio::spawn(async move {
            let outcome = tokio::select! {
                biased;
                _ = &mut cancel_rx => {
                    conn.close(0u32.into(), b"request cancelled");
                    None
                }
                result = timeout(TEAM_NEARBY_APPROVAL_WINDOW, read_team_wire_message(&mut recv)) => {
                    // A cancellation can arrive between polling the two branches.
                    // Every accepted cancellation wins. Once installation starts,
                    // a late cancel must fail instead of reporting false success.
                    cancel_rx.close();
                    if cancel_rx.try_recv().is_ok() {
                        conn.close(0u32.into(), b"request cancelled");
                        None
                    } else {
                        result.ok().and_then(Result::ok).flatten()
                    }
                }
            };
            match outcome {
                Some(TeamWireMessage::TeamNearbyApproved(snapshot)) => {
                    let installed = async {
                        let mgr = TeamCircleManager::from_snapshot(*snapshot)?;
                        let tid = mgr.team_circle_id();
                        if tid == HOST_CHOOSES || mgr.is_dissolved()
                            || mgr.policy().expires_at_ms.is_some_and(|end| end <= now_unix_ms())
                            || (team_circle_id != HOST_CHOOSES && tid != team_circle_id)
                            || !matches!(mgr.role_of_device(&host_dev_id), Some(TeamRole::Host | TeamRole::CoHost))
                            || !mgr.find_device(&eng.device_id()).is_some_and(|(user, _)|
                                user.profile.user_id == eng.user_identity().user_id)
                            || eng.team_circles.read().expect("team_circles lock").get(&tid).is_some()
                        {
                            return Err(EngineError::TeamJoin(TeamJoinError::UnexpectedMessage));
                        }
                        eng.install_joined_team_snapshot(mgr.snapshot().clone(), Some(host_dev_id), Some(target_addr), Some(request_id)).await
                    }.await;
                    if installed.is_ok() {
                        let _ = write_team_wire_message(&mut send, &TeamWireMessage::TeamNearbyJoined).await;
                        let _ = send.finish();
                        let _ = timeout(Duration::from_secs(2), send.stopped()).await;
                    } else {
                        warn!("failed installing nearby-approved Team Circle");
                    }
                }
                Some(TeamWireMessage::TeamNearbyRejected(reason)) => {
                    debug!("nearby Team Circle join rejected: {reason}");
                }
                _ => {
                    debug!("nearby Team Circle join timed out or closed");
                }
            }
            eng.team_runtime
                .pending_nearby_joins
                .lock()
                .expect("pending nearby joins lock")
                .remove(&request_id);
            let _ = eng.events.send(EngineEvent::TeamNearbyJoinChanged);
            drop(conn);
        });

        Ok(prompt)
    }

    /// Host/CoHost decision for a pending incoming LAN Nearby Team Circle join request.
    pub fn respond_team_nearby_join(
        &self,
        request_id: Uuid,
        approve: bool,
    ) -> Result<(), EngineError> {
        let selected = if approve {
            Some(self.pending_team_nearby_joins().into_iter()
                .find(|p| p.request_id == request_id && p.incoming)
                .ok_or_else(|| EngineError::State("Team request expired".into()))?.team_circle_id)
        } else { None };
        self.respond_team_join_in(request_id, selected)
    }

    pub fn respond_team_join_in(
        &self,
        request_id: Uuid,
        selected: Option<TeamCircleId>,
    ) -> Result<(), EngineError> {
        match selected {
            Some(tid) => self.queue_team_approval(request_id, tid).map(drop),
            None => self.answer_nearby_request(request_id, None),
        }
    }

    fn queue_team_approval(
        &self,
        request_id: Uuid,
        tid: TeamCircleId,
    ) -> Result<oneshot::Receiver<TeamCircleId>, EngineError> {
        let pending = self.pending_team_nearby_joins().into_iter()
            .find(|p| p.incoming && p.request_id == request_id
                && (p.team_circle_id == HOST_CHOOSES || p.team_circle_id == tid));
        if tid == HOST_CHOOSES || !self.team_circles.read().expect("team_circles lock")
            .get(&tid).is_some_and(|c| c.policy().join_policy == TeamJoinPolicy::CodeAndNearby
                && pending.is_some_and(|p| !c.is_active_device(&p.peer_device_id))
                && self.can_approve_team_join(c, now_unix_ms()))
        {
            return Err(EngineError::State("Choose an available circle".into()));
        }
        let (tx, rx) = oneshot::channel();
        self.answer_nearby_request(request_id, Some(NearbyApproval::Existing(tid, tx)))?;
        Ok(rx)
    }

    /// Interactive clients should only announce admission after the guest has
    /// acknowledged the snapshot or established an authenticated Team link.
    pub async fn approve_team_join_in(
        &self,
        request_id: Uuid,
        tid: TeamCircleId,
    ) -> Result<TeamCircleId, EngineError> {
        self.queue_team_approval(request_id, tid)?.await
            .map_err(|_| EngineError::State("The join request has ended".into()))
    }

    /// Build in memory only. The live connection commits the first guest and
    /// the circle in the same snapshot after checking the device again.
    pub async fn create_circle_for_team_join(
        &self,
        request_id: Uuid,
        name: String,
    ) -> Result<TeamCircleId, EngineError> {
        if !self.pending_team_nearby_joins().iter().any(|p| p.incoming
            && p.request_id == request_id && p.team_circle_id == HOST_CHOOSES)
        {
            return Err(EngineError::State("This request cannot create a circle".into()));
        }
        let draft = self.prepare_team_circle(CreateTeamCircleParams {
            name,
            ttl_mode: TeamTtlMode::Persistent,
            ..Default::default()
        })?;
        let (tx, rx) = oneshot::channel();
        self.answer_nearby_request(request_id, Some(NearbyApproval::Create(Box::new(draft), tx)))?;
        rx.await.map_err(|_| EngineError::State("The join request has ended".into()))
    }

    fn answer_nearby_request(
        &self,
        request_id: Uuid,
        selected: Option<NearbyApproval>,
    ) -> Result<(), EngineError> {
        {
            let mut pending = self
                .team_runtime
                .pending_nearby_joins
                .lock()
                .expect("pending nearby joins lock");
            let request = pending
                .get_mut(&request_id)
                .filter(|p| p.prompt.incoming || selected.is_none())
                .ok_or_else(|| EngineError::State("This nearby Team join request has ended".into()))?;
            let sender = request.response.take()
                .ok_or_else(|| EngineError::State("This nearby Team join request has ended".into()))?;
            // Sending a oneshot is synchronous. Remove an outgoing prompt
            // atomically with a successful cancellation, never before it.
            sender.send(selected)
                .map_err(|_| EngineError::State("This nearby Team join request has expired".into()))?;
            if !request.prompt.incoming {
                pending.remove(&request_id);
            }
        }
        let _ = self.events.send(EngineEvent::TeamNearbyJoinChanged);
        Ok(())
    }

    /// Revokes either a single teammate device (`device_id = Some(...)`) or an entire teammate user
    /// (`device_id = None`), rotates `team_secret_epoch_key`, purges outbox capability grants,
    /// delivers a key-free `TeamRevocationNotice`, closes revoked `/unisync/team/1` links immediately,
    /// and distributes the new epoch + `TeamKeyGrant` to remaining active members.
    pub async fn revoke_team_member(
        self: &Arc<Self>,
        team_circle_id: TeamCircleId,
        user_id: UserId,
        device_id: Option<DeviceId>,
        reason: Option<String>,
    ) -> Result<(), EngineError> {
        self.revoke_team_access(team_circle_id, user_id, device_id, reason, None).await
    }

    async fn revoke_team_access(
        self: &Arc<Self>,
        team_circle_id: TeamCircleId,
        user_id: UserId,
        device_id: Option<DeviceId>,
        reason: Option<String>,
        failed_admission: Option<&TeamEpoch>,
    ) -> Result<(), EngineError> {
        let now = now_unix_ms();
        let reason_str = reason.unwrap_or_else(|| "revoked by host".into());

        let (revoked_devices, outcome, remaining_devices) = {
            let mut reg = self.team_circles.write().expect("team_circles lock");
            let mgr = reg
                .get_mut(&team_circle_id)
                .ok_or_else(|| EngineError::State("team circle not found".into()))?;
            let target_devices: Vec<DeviceId> = match device_id {
                Some(did) => vec![did],
                None => mgr
                    .find_user(&user_id)
                    .map(|u| u.devices.iter().map(|d| d.profile.device_id).collect())
                    .unwrap_or_default(),
            };
            let mut next = mgr.clone();
            let outcome = match (device_id, failed_admission) {
                (Some(did), Some(admission)) => {
                    if !next.is_current_admission(did, admission) {
                        return Ok(());
                    }
                    next.abort_admission(&self.identity, did, admission, now)?
                }
                (Some(did), None) => next.revoke_device(&self.identity, did, reason_str, now)?,
                (None, _) => next.revoke_user(&self.identity, user_id, reason_str, now)?,
            };
            let local_role = next
                .role_of_device(&self.device_id())
                .unwrap_or(TeamRole::Host);
            self.storage
                .save_team_circle_snapshot(next.snapshot(), local_role)?;
            let remaining: Vec<DeviceId> = next
                .active_devices()
                .into_iter()
                .map(|d| d.profile.device_id)
                .filter(|&d| d != self.device_id())
                .collect();
            *mgr = next;
            // Every code and invitation given out so far ends with the
            // membership. An unfinished join may be tried again with the same one.
            if failed_admission.is_none() {
                self.withdraw_team_join_credential(team_circle_id);
            }
            (target_devices, outcome, remaining)
        };

        self.arm_team_join_credentials();
        self.prune_revoked_team_dispatches(team_circle_id);

        // Send key-free revocation notice to revoked device(s), then immediately sever their links.
        let notice = TeamWireMessage::TeamRevocationNotice {
            team_circle_id,
            epochs_until_revocation: outcome.notice_prefix,
        };
        for &revoked_dev in &revoked_devices {
            let link = self
                .team_runtime
                .team_links
                .write()
                .await
                .remove(&(revoked_dev, team_circle_id));
            if let Some(link) = link {
                let _ = timeout(
                    Duration::from_secs(2),
                    send_team_message_on_conn(&link.conn, &notice),
                )
                .await;
                link.conn
                    .close(QUIC_ERR_UNTRUSTED_TEAM_PEER.into(), b"revoked");
            }
        }
        self.team_runtime.roster_changed.send_replace(());

        // Broadcast signed revocation epoch + hash-bound rotated key grant concurrently to remaining active members.
        let ep_msg = TeamWireMessage::TeamEpochUpdate(outcome.epoch);
        let grant_msg = TeamWireMessage::TeamKeyGrant(outcome.key_grant);
        self.broadcast_team_messages(remaining_devices, team_circle_id, vec![ep_msg, grant_msg])
            .await;

        self.refresh_team_mdns_advertisement();
        let _ = self.events.send(EngineEvent::TeamCirclesChanged);
        Ok(())
    }

    /// Leaves (or, for Host, dissolves) a Team Circle, notifies connected members, wipes local
    /// secret snapshots & unpromoted inbox items (preserving promoted Personal clips!), and closes links.
    pub async fn leave_team_circle(
        self: &Arc<Self>,
        team_circle_id: TeamCircleId,
        dissolve: bool,
    ) -> Result<(), EngineError> {
        let now = now_unix_ms();
        let status = if dissolve {
            TeamCircleStatus::Dissolved
        } else {
            TeamCircleStatus::Left
        };
        let (signed_epoch, peers_to_notify) = {
            let mut reg = self.team_circles.write().expect("team_circles lock");
            let Some(mgr) = reg.get(&team_circle_id) else {
                self.storage.wipe_team_circle_credentials(team_circle_id, status, now)?;
                drop(reg);
                self.discard_team_dispatches(team_circle_id);
                return Ok(());
            };
            let mut next = mgr.clone();
            // Sign first. A refused or failed departure must not look like a
            // successful one while everybody else still sees this device.
            let epoch = if next.is_dissolved() || !next.is_active_device(&self.device_id()) {
                None
            } else if dissolve {
                Some(next.dissolve(&self.identity, "dissolved by host", now)?)
            } else {
                match next.leave_device(&self.identity, now) {
                    Ok(epoch) => Some(epoch),
                    // Nobody may be kept in a team that can no longer change.
                    Err(TeamCircleError::HistoryFull) => None,
                    Err(err) => return Err(err.into()),
                }
            };
            if epoch.is_some() {
                // Members that are offline now ask for this when they return.
                self.storage.save_team_farewell(team_circle_id, &next.snapshot().epoch_chain, now)?;
            }
            // Wipe local team secret key, active member roster, outbox & unpromoted Team Inbox items.
            self.storage.wipe_team_circle_credentials(team_circle_id, status, now)?;
            let peers = self.other_team_devices(mgr);
            reg.remove(&team_circle_id);
            (epoch, peers)
        };
        self.withdraw_team_join_credential(team_circle_id);

        // Tell the others before anything below closes the connections.
        if let Some(ep) = signed_epoch {
            let msg = TeamWireMessage::TeamEpochUpdate(ep);
            self.broadcast_team_messages(peers_to_notify, team_circle_id, vec![msg])
                .await;
        }
        self.finish_pending_separation();
        self.discard_team_dispatches(team_circle_id);
        self.request_team_file_cleanup();

        // Close all QUIC team links for this circle ONLY (other Team Circles stay intact!).
        {
            let mut links = self.team_runtime.team_links.write().await;
            links.retain(|(_, tid), link| {
                if *tid == team_circle_id {
                    link.conn.close(0u32.into(), b"left team circle");
                    false
                } else {
                    true
                }
            });
        }

        self.refresh_team_mdns_advertisement();
        let _ = self.events.send(EngineEvent::TeamCirclesChanged);
        let _ = self.events.send(EngineEvent::TeamInboxChanged);
        Ok(())
    }

    // ── 6-Layer Local Sensitive Item Shield ─────────────────────────────────────────────────────

    /// Screens staged items locally across all 6 layers (OTP, JWT/Bearer, Credentials, Password
    /// Heuristic, Sensitive Files / OCR / Pending OCR, and Personal Space Guard).
    pub fn screen_items_shield(
        &self,
        item_ids: &[Uuid],
        target_team_space: Option<SpaceId>,
    ) -> Result<HashMap<Uuid, ShieldVerdict>, EngineError> {
        let report = self.screen_batch_shield(item_ids, target_team_space)?;
        Ok(report
            .verdicts
            .into_iter()
            .map(|v| (v.item_id, v))
            .collect())
    }

    /// Runs [`crate::team_shield::screen_batch`] across staged items and returns aggregate counts + verdicts.
    pub fn screen_batch_shield(
        &self,
        item_ids: &[Uuid],
        target_team_space: Option<SpaceId>,
    ) -> Result<BatchShieldReport, EngineError> {
        let item_spaces = self.storage.get_items_spaces(item_ids)?;
        let mut records = Vec::with_capacity(item_ids.len());
        for &id in item_ids {
            if let Some(rec) = self.storage.get_item(id)? {
                let space = item_spaces.get(&id).map_or(SpaceId::Personal, |(s, _)| *s);
                records.push((rec, space));
            }
        }
        self.screen_records(records, target_team_space.unwrap_or(SpaceId::Work))
    }

    /// Screens exactly these versions, including text that is stored as a file.
    fn screen_records(
        &self,
        records: Vec<(PasteRecord, SpaceId)>,
        target_space: SpaceId,
    ) -> Result<BatchShieldReport, EngineError> {
        let spaces_enabled = self.spaces_enabled();
        let mut owned: Vec<(PasteRecord, ShieldContext)> = Vec::with_capacity(records.len());

        for (mut rec, item_space) in records {
            for rep in &mut rec.representations {
                let Some(blob) = rep.blob_ref.as_ref().filter(|_| {
                    !matches!(rep.rep_type, PasteType::Image | PasteType::File)
                }) else { continue };
                match self.blob_store.read_chunk(
                    &blob.blob_hash, None, 0, crate::team_shield::MAX_SHIELD_INSPECT_BYTES as u32,
                ) {
                    Ok((mut text, _, _)) => {
                        // The cut can fall inside a character.
                        if let Err(cut) = std::str::from_utf8(&text) {
                            if cut.error_len().is_none() {
                                text.truncate(cut.valid_up_to());
                            }
                        }
                        rep.inline_data = Some(text);
                    }
                    Err(err) => debug!("Screening only the preview of a clip: {err}"),
                }
            }
            let ocr_status = if rec.primary_type == PasteType::Image {
                if rec.ocr_text.is_some() {
                    OcrStatus::Completed
                } else {
                    OcrStatus::Pending
                }
            } else {
                OcrStatus::NotApplicable
            };
            let ctx = if spaces_enabled {
                ShieldContext::with_spaces(item_space, target_space).with_ocr_status(ocr_status)
            } else {
                ShieldContext::work_item().with_ocr_status(ocr_status)
            };
            owned.push((rec, ctx));
        }

        let refs: Vec<(&PasteRecord, ShieldContext)> =
            owned.iter().map(|(r, c)| (r, *c)).collect();
        Ok(screen_batch(&refs))
    }

    /// Direct engine wrapper verifying whether `recipient_device_id` holds a live capability grant
    /// to pull `blob_hash` for `dispatch_id` (`status = 'streaming'`, `decision IN ('accepted', 'verified')`).
    pub fn check_team_blob_pull_authorized(
        &self,
        dispatch_id: DispatchId,
        recipient_device_id: DeviceId,
        blob_hash: &[u8; 32],
    ) -> Result<bool, EngineError> {
        Ok(self.storage.authorize_team_blob_pull(
            dispatch_id,
            recipient_device_id,
            blob_hash,
            now_unix_ms(),
        )?)
    }

    // ── Selective Split-Route Team Batch Dispatch & Receipt Matrix ──────────────────────────────

    /// Dispatches a split-route selective batch (e.g. 10 -> Maya, 6 -> Alex, 2 -> Priya) across
    /// active members of `plan.team_circle_id`. Never reveals cross-recipient batch metadata on the wire.
    pub async fn dispatch_team_batch(
        self: &Arc<Self>,
        plan: TeamDispatchPlan,
    ) -> Result<TeamDispatchBatchReceipt, EngineError> {
        self.dispatch_team_batch_inner(plan, None).await
    }

    /// Changes to the payload, classification, or Space invalidate prior review.
    pub fn team_clip_review_version(record: &PasteRecord, space: SpaceId) -> String {
        let mut hash = blake3::Hasher::new();
        hash.update(record.id.as_bytes());
        hash.update(&record.content_hash);
        hash.update(&record.updated_hlc.physical_ms.to_le_bytes());
        hash.update(&record.updated_hlc.logical.to_le_bytes());
        hash.update(&record.updated_hlc.node_id.0);
        hash.update(&[space.as_u8()]);
        if let Some(text) = &record.ocr_text {
            hash.update(text.as_bytes());
        }
        hash.finalize().to_hex().to_string()
    }

    /// Require the same versions used by the native preview and Shield approval.
    pub async fn dispatch_reviewed_team_batch(
        self: &Arc<Self>,
        plan: TeamDispatchPlan,
        versions: HashMap<Uuid, String>,
        target: SpaceId,
    ) -> Result<TeamDispatchBatchReceipt, EngineError> {
        self.dispatch_team_batch_inner(plan, Some((versions, target))).await
    }

    async fn dispatch_team_batch_inner(
        self: &Arc<Self>,
        plan: TeamDispatchPlan,
        review: Option<(HashMap<Uuid, String>, SpaceId)>,
    ) -> Result<TeamDispatchBatchReceipt, EngineError> {
        // A delayed share must not submit work on an engine that has shut down.
        if self.connectivity.stopped.load(Ordering::Acquire) {
            return Err(EngineError::State("Team dispatch stopped".into()));
        }
        let now = now_unix_ms();
        if plan.routes.is_empty() {
            return Err(EngineError::State(
                "Select at least one teammate to dispatch items".into(),
            ));
        }

        let mgr = {
            let reg = self.team_circles.read().expect("team_circles lock");
            let mgr = reg
                .get(&plan.team_circle_id)
                .cloned()
                .ok_or_else(|| EngineError::State("Team Circle not found".into()))?;
            if mgr.is_dissolved()
                || mgr.policy().expires_at_ms.is_some_and(|exp| exp <= now)
            {
                return Err(EngineError::TeamCircle(TeamCircleError::Dissolved));
            }
            if !mgr.is_active_device(&self.device_id()) {
                return Err(EngineError::TeamCircle(TeamCircleError::UnauthorizedAuthor(
                    self.device_id(),
                )));
            }
            mgr
        };

        let sender_profile = self
            .team_runtime
            .user_profile
            .read()
            .expect("user profile lock")
            .clone();
        let sender_device_id = self.device_id();
        let sender_device_name = self.local_profile().device_name;
        let batch_id = BatchId::new();

        let mut unique_items = HashSet::new();
        let mut unique_recipients = HashSet::new();
        let mut total_target_devices = 0u32;
        for route in &plan.routes {
            unique_recipients.insert(route.recipient_user_id);
            for &id in &route.item_ids {
                unique_items.insert(id);
            }
            total_target_devices =
                total_target_devices.saturating_add(route.recipient_device_ids.len() as u32);
        }

        // Freeze the whole batch before creating any receipts. A concurrent edit
        // must never substitute new bytes for a previously approved item ID.
        let mut sources = HashMap::with_capacity(unique_items.len());
        let mut source_spaces = HashMap::with_capacity(unique_items.len());
        for &id in &unique_items {
            let (record, space) = self.storage.get_visible_item_with_space(id, now)?
                .ok_or_else(|| EngineError::State("Clip unavailable. Review the selection.".into()))?;
            if let Some((versions, _)) = &review {
                if versions.get(&id) != Some(&Self::team_clip_review_version(&record, space))
                    || !self.item_in_active_space(id)?
                {
                    return Err(EngineError::State("A clip changed. Review the selection again.".into()));
                }
            }
            source_spaces.insert(id, space);
            sources.insert(id, record);
        }

        // Callers show this check to the user. Sending repeats it on the exact
        // versions that leave this device, so no caller can skip it.
        let target_space = review.as_ref().map_or(SpaceId::Work, |(_, target)| *target);
        let to_screen: Vec<_> = sources.values()
            .map(|rec| (rec.clone(), source_spaces[&rec.id])).collect();
        let engine = self.clone();
        let report = tokio::task::spawn_blocking(move || engine.screen_records(to_screen, target_space))
            .await
            .map_err(|e| EngineError::State(e.to_string()))??;
        let withheld: HashMap<Uuid, String> = report.verdicts.into_iter()
            .filter(|v| v.excluded_by_default)
            .map(|v| {
                let label = v.matches.iter()
                    .find(|m| m.severity != crate::team_shield::ShieldSeverity::Advisory)
                    .map(|m| m.label.clone()).unwrap_or_default();
                (v.item_id, label)
            })
            .collect();

        let batch_row = TeamDispatchBatchRow {
            batch_id,
            team_circle_id: plan.team_circle_id,
            total_unique_items: unique_items.len() as u32,
            total_recipients: unique_recipients.len() as u32,
            total_target_devices,
            created_at_ms: now,
        };
        // Prepare every recipient before storing anything. An error must mean
        // that nobody receives this batch.
        let mut prepared = Vec::new();
        let mut platforms = Vec::new();

        for route in &plan.routes {
            if route.item_ids.is_empty() {
                continue;
            }
            if route.item_ids.len() > MAX_TEAM_DISPATCH_ITEMS {
                return Err(EngineError::State(format!(
                    "Dispatch exceeds maximum {MAX_TEAM_DISPATCH_ITEMS} items per recipient"
                )));
            }
            let recipient_user = mgr
                .find_user(&route.recipient_user_id)
                .ok_or_else(|| {
                    EngineError::State(format!(
                        "Recipient {} is not an active member of this Team Circle",
                        route.recipient_user_id
                    ))
                })?;

            // Load source PasteRecords for this route.
            let records: Vec<_> = route.item_ids.iter().map(|id| sources[id].clone()).collect();
            let overridden_set: HashSet<Uuid> =
                route.overridden_secret_item_ids.iter().copied().collect();
            if let Some(label) = records.iter()
                .filter(|r| !overridden_set.contains(&r.id)).find_map(|r| withheld.get(&r.id))
            {
                return Err(EngineError::State(format!(
                    "An item may be sensitive ({label}). Review it before sending."
                )));
            }
            let sizes: Vec<u64> = records.iter().map(|r| r.total_size_bytes).collect();
            if !within_limits(&sizes) {
                return Err(EngineError::State(
                    "These items are too large to send to a team (2 GB per item, 4 GB in total)".into(),
                ));
            }
            let has_overridden = records.iter().any(|r| overridden_set.contains(&r.id));

            let requested_ttl_ms = if plan.ttl_secs > 0 {
                Some(plan.ttl_secs.saturating_mul(1_000))
            } else if has_overridden {
                Some(DEFAULT_OVERRIDDEN_SECRET_TTL_MS)
            } else {
                None
            };
            let expires_at_ms = match (
                requested_ttl_ms.map(|ttl| now.saturating_add(ttl)),
                mgr.policy().expires_at_ms,
            ) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };

            for &recipient_device_id in &route.recipient_device_ids {
                let Some((owner, dev_entry)) = mgr.find_device(&recipient_device_id) else {
                    return Err(EngineError::State(format!(
                        "Device {recipient_device_id} is not an active device in this Team Circle"
                    )));
                };
                if owner.profile.user_id != route.recipient_user_id {
                    return Err(EngineError::State(
                        "Device does not belong to specified recipient user".into(),
                    ));
                }

                let dispatch_id = DispatchId::new();
                let mut item_rows = Vec::with_capacity(records.len());
                let mut total_bytes = 0u64;
                let mut bindings = Vec::with_capacity(records.len());

                for (idx, rec) in records.iter().enumerate() {
                    let idx_u32 = idx as u32;
                    let is_overridden = overridden_set.contains(&rec.id);
                    let summary = build_team_offer_summary(idx_u32, rec, is_overridden)?;
                    bindings.push(team_payload_digest(&build_sanitized_team_payload(
                        idx_u32, summary.team_item_id, rec,
                    ))?);
                    let (primary_blob_hash, _) = extract_planned_blobs(rec);
                    total_bytes = total_bytes.saturating_add(summary.total_size_bytes);
                    item_rows.push(TeamDispatchItemRow {
                        dispatch_id,
                        item_index: idx_u32,
                        team_item_id: summary.team_item_id,
                        source_paste_id: Some(rec.id),
                        primary_type: summary.primary_type,
                        title_preview: summary.title_preview.clone(),
                        content_hash: summary.content_hash,
                        blob_hash: primary_blob_hash,
                        total_size_bytes: summary.total_size_bytes,
                        sender_overridden_secret: is_overridden,
                        decision: TeamDispatchItemDecision::Pending,
                        verified_blake3: None,
                        summary,
                    });
                }

                let dispatch_row = TeamDispatchRow {
                    dispatch_id,
                    batch_id: Some(batch_id),
                    team_circle_id: plan.team_circle_id,
                    direction: TeamDispatchDirection::Outgoing,
                    sender_user_id: sender_profile.user_id,
                    sender_user_name: sender_profile.display_name.clone(),
                    sender_device_id,
                    sender_device_name: sender_device_name.clone(),
                    recipient_user_id: recipient_user.profile.user_id,
                    recipient_user_name: recipient_user.profile.display_name.clone(),
                    recipient_device_id,
                    recipient_device_name: dev_entry.profile.device_name.clone(),
                    status: TeamDispatchStatus::Offering,
                    note: route.note.clone(),
                    total_items: item_rows.len() as u32,
                    accepted_items: 0,
                    total_bytes,
                    transferred_bytes: 0,
                    aggregate_blake3: None,
                    error_reason: None,
                    expires_at_ms,
                    created_at_ms: now,
                    updated_at_ms: now,
                };
                platforms.push(dev_entry.profile.platform);
                prepared.push(NewTeamDispatch { row: dispatch_row, items: item_rows, bindings });
            }
        }

        let mut device_receipts = Vec::with_capacity(prepared.len());
        let mut dispatch_jobs = Vec::with_capacity(prepared.len());
        if !prepared.is_empty() {
            self.storage.insert_dispatch_plan(
                &batch_row,
                &prepared,
                review.as_ref().map(|(_, target)| (&source_spaces, *target)),
            )?;
        }
        for (new, platform) in prepared.iter().zip(platforms) {
            #[cfg(test)]
            {
                let pause = self.team_runtime.dispatch_publication_pause.lock().unwrap().take();
                if let Some(pause) = pause {
                    pause.persisted.send(new.row.dispatch_id).unwrap();
                    pause.resume.await.unwrap();
                }
            }

            // The queue worker owns the live channels once this row is visible.
            device_receipts.push(device_receipt(&new.row, platform));
            dispatch_jobs.push((new.row.dispatch_id, new.row.recipient_device_id));
        }

        if device_receipts.is_empty() {
            return Err(EngineError::State(
                "No target devices or items selected for Team dispatch".into(),
            ));
        }

        let batch_receipt = {
            let mut receipts = self.team_runtime.batch_receipts.lock().expect("batch receipts lock");
            // A queue worker may have updated a row before this batch was published.
            for receipt in &mut device_receipts {
                if let Ok(Some(row)) = self.storage.get_team_dispatch(receipt.dispatch_id) {
                    *receipt = device_receipt(&row, receipt.recipient_platform);
                }
            }
            let batch_receipt = TeamDispatchBatchReceipt {
                batch_id,
                team_circle_id: plan.team_circle_id,
                team_circle_name: mgr.policy().name.clone(),
                created_at_ms: now,
                ttl_secs: plan.ttl_secs,
                device_receipts,
            };
            receipts.insert(batch_id, batch_receipt.clone());
            let _ = self.events.send(EngineEvent::TeamReceiptUpdated(batch_receipt.clone()));
            batch_receipt
        };

        for (dispatch_id, peer) in dispatch_jobs {
            self.schedule_team_retry(dispatch_id, TeamRetryKind::Offer, peer);
        }

        Ok(batch_receipt)
    }

    // A local leave or remote revocation invalidates both directions, even
    // when an offline send has no worker that can observe the cancellation.
    fn discard_team_dispatches(&self, team: TeamCircleId) {
        self.team_runtime.roster_changed.send_replace(());
        self.team_runtime
            .outgoing_dispatches
            .lock()
            .expect("outgoing dispatches lock")
            .retain(|_, state| {
                if state.team_circle_id == team {
                    state.cancel_flag.store(true, Ordering::Release);
                    state.cancel_notify.notify_waiters();
                    return false;
                }
                true
            });
        self.team_runtime
            .pending_incoming_offers
            .lock()
            .expect("pending offers lock")
            .retain(|_, offer| offer.snapshot.team_circle_id != team);
        self.team_runtime
            .incoming_collectors
            .lock()
            .expect("incoming collectors lock")
            .retain(|_, collector| collector.team_circle_id != team);
    }

    // Queued offers retain the reviewed records for reconnect. A terminal
    // dispatch must release them even on early returns or external expiry.
    fn dispatch_finished(&self, id: DispatchId) -> bool {
        match self.load_team_dispatch(id) {
            Ok(Some(row)) => !matches!(
                row.status,
                TeamDispatchStatus::Offering
                    | TeamDispatchStatus::QueuedOffline
                    | TeamDispatchStatus::AwaitingConsent
                    | TeamDispatchStatus::Streaming
            ),
            Ok(None) => true,
            Err(_) => false,
        }
    }

    fn prune_revoked_team_dispatches(&self, team: TeamCircleId) {
        self.prune_finished_outgoing();
        let active: HashSet<_> = {
            let reg = self.team_circles.read().expect("team_circles lock");
            let Some(mgr) = reg.get(&team) else { return };
            mgr.active_devices().into_iter().map(|d| d.profile.device_id).collect()
        };
        // The snapshot transaction may have failed. Do not rely on terminal
        // rows alone to revoke a grant that is already streaming.
        self.team_runtime.outgoing_dispatches.lock().expect("outgoing dispatches lock")
            .retain(|_, state| {
                if state.team_circle_id == team && !active.contains(&state.recipient_device_id) {
                    state.cancel_flag.store(true, Ordering::Release);
                    state.cancel_notify.notify_waiters();
                    return false;
                }
                true
            });
        self.team_runtime.pending_incoming_offers.lock().expect("pending offers lock")
            .retain(|_, offer| offer.snapshot.team_circle_id != team
                || active.contains(&offer.snapshot.sender_device_id));
        self.team_runtime.incoming_collectors.lock().expect("incoming collectors lock")
            .retain(|_, col| col.team_circle_id != team || active.contains(&col.sender_device_id));
    }

    fn prune_finished_outgoing(&self) {
        let mut out = self
            .team_runtime
            .outgoing_dispatches
            .lock()
            .expect("outgoing dispatches lock");
        out.retain(|&id, st| {
            if self.dispatch_finished(id) {
                st.cancel_flag.store(true, Ordering::Release);
                st.cancel_notify.notify_waiters();
                return false;
            }
            true
        });
    }

    fn schedule_team_retry(self: &Arc<Self>, id: DispatchId, kind: TeamRetryKind, peer: DeviceId) -> bool {
        if self.connectivity.stopped.load(Ordering::Acquire) {
            return false;
        }
        let Some(claim) = self.team_runtime.claim_retry(id, kind, peer) else {
            return false;
        };
        let engine = self.clone();
        tokio::spawn(async move {
            match kind {
                TeamRetryKind::Offer => engine.run_outgoing_team_dispatch(id, claim).await,
                TeamRetryKind::Closure => {
                    let _claim = claim;
                    engine.deliver_team_closure(id, peer).await;
                }
                TeamRetryKind::Response => {
                    let _claim = claim;
                    if let Err(err) = engine.deliver_team_response(id).await {
                        debug!(%id, "Team consent pending: {err}");
                    }
                }
            }
        });
        true
    }

    fn flush_team_closures(self: &Arc<Self>, target: Option<(DeviceId, TeamCircleId)>) {
        if let Ok(closures) = self.storage.pending_team_closures(target, now_unix_ms()) {
            for (id, peer) in closures {
                self.schedule_team_retry(id, TeamRetryKind::Closure, peer);
            }
        }
    }

    async fn deliver_team_closure(self: &Arc<Self>, id: DispatchId, peer: DeviceId) {
        if !matches!(self.storage.record_team_closure_attempt(id, now_unix_ms()), Ok(true)) {
            return;
        }
        let Ok(Some(row)) = self.load_team_dispatch(id) else { return };
        if !matches!(row.status, TeamDispatchStatus::Failed | TeamDispatchStatus::Cancelled) || row.direction != TeamDispatchDirection::Outgoing
            || row.sender_device_id != self.device_id() || row.recipient_device_id != peer
            || !self.dispatch_recipient_current(&row)
        {
            return;
        }
        let Ok(conn) = self.ensure_team_connected(peer, row.team_circle_id).await else { return };
        let msg = TeamWireMessage::TeamDispatchCancel {
            dispatch_id: id,
            reason: Some(if row.status == TeamDispatchStatus::Cancelled {
                "cancelled by user".into()
            } else {
                "Sender closed this offer. Ask them to review and resend.".into()
            }),
        };
        if self.dispatch_recipient_current(&row)
            && !self.connectivity.stopped.load(Ordering::Acquire)
            && send_team_message_on_conn(&conn, &msg).await.is_ok()
        {
            let _ = self.storage.confirm_team_closure(id);
        }
    }

    async fn run_outgoing_team_dispatch(
        self: &Arc<Self>,
        dispatch_id: DispatchId,
        claim: TeamRetryClaim,
    ) {
        {
            let mut inflight = self
                .team_runtime
                .inflight_outgoing_dispatches
                .lock()
                .expect("inflight dispatches lock");
            if !inflight.insert(dispatch_id) {
                return;
            }
        }
        struct InflightGuard<'a>(&'a TeamRuntime, DispatchId, bool);
        impl Drop for InflightGuard<'_> {
            fn drop(&mut self) {
                if !self.2 {
                    return;
                }
                if let Ok(mut out) = self.0.outgoing_dispatches.lock() {
                    if let Some(st) = out.get_mut(&self.1) {
                        if st.consent_tx.as_ref().is_some_and(|tx| tx.is_closed()) {
                            st.consent_tx = None;
                        }
                    }
                    if let Ok(mut set) = self.0.inflight_outgoing_dispatches.lock() {
                        set.remove(&self.1);
                    }
                } else if let Ok(mut set) = self.0.inflight_outgoing_dispatches.lock() {
                    set.remove(&self.1);
                }
                self.0.inflight_changed.notify_waiters();
            }
        }
        let mut inflight_guard = InflightGuard(&self.team_runtime, dispatch_id, true);

        {
            let _attempt = ReceiptAttempt(&self.team_runtime.unstaged_receipts, dispatch_id);
            self.try_outgoing_team_dispatch(dispatch_id, claim).await;
        }

        let finished = self.dispatch_finished(dispatch_id);
        let resume_pending = {
            let mut out = self
                .team_runtime
                .outgoing_dispatches
                .lock()
                .expect("outgoing dispatches lock");
            let mut inflight = self
                .team_runtime
                .inflight_outgoing_dispatches
                .lock()
                .expect("inflight dispatches lock");
            inflight.remove(&dispatch_id);
            self.team_runtime.inflight_changed.notify_waiters();
            inflight_guard.2 = false;
            if finished {
                if let Some(st) = out.remove(&dispatch_id) {
                    st.cancel_flag.store(true, Ordering::Release);
                    st.cancel_notify.notify_waiters();
                }
                None
            } else if let Some(st) = out.get_mut(&dispatch_id) {
                if st.consent_tx.as_ref().is_some_and(|tx| tx.is_closed()) {
                    st.consent_tx = None;
                }
                if !self.connectivity.stopped.load(Ordering::Acquire) {
                    st.pending_decision
                        .take()
                        .map(|d| (st.recipient_device_id, st.team_circle_id, d))
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some((peer_id, tid, decision)) = resume_pending {
            let eng = self.clone();
            tokio::spawn(async move {
                eng.resume_outgoing_dispatch_after_response(dispatch_id, peer_id, tid, decision)
                    .await;
            });
        }
    }

    fn load_outgoing_manifest(
        &self,
        dispatch_id: DispatchId,
        row: &TeamDispatchRow,
    ) -> Option<Vec<TeamDispatchItemRow>> {
        let Ok(items) = self.storage.list_dispatch_items(dispatch_id) else {
            return None;
        };

        // A queued or recovered dispatch cannot inherit consent for edited content.
        if !valid_team_manifest(row, &items) {
            self.fail_outgoing_dispatch(dispatch_id, "Incomplete manifest. Review and send again.");
            return None;
        }
        Some(items)
    }

    fn validate_outgoing_sources(
        &self,
        dispatch_id: DispatchId,
        items: &[TeamDispatchItemRow],
    ) -> Option<()> {
        let Ok(reviewed) = self.storage.dispatch_review_spaces(dispatch_id) else {
            self.fail_outgoing_dispatch(dispatch_id, "Cannot verify the original Spaces.");
            return None;
        };
        for item in items {
            let current = item.source_paste_id.and_then(|id| {
                self.storage
                    .get_visible_item_with_space(id, now_unix_ms())
                    .ok()
                    .flatten()
            });
            if current.is_none_or(|(record, space)| {
                record.content_hash != item.content_hash
                    || (!reviewed.is_empty()
                        && reviewed.get(&item.item_index).is_none_or(|(source, target)| {
                            *source != space
                                || (self.get_spaces_state().work_safe
                                    && (space != SpaceId::Work || *target != SpaceId::Work))
                        }))
            }) {
                self.fail_outgoing_dispatch(dispatch_id, "Source changed. Review and send again.");
                return None;
            }
        }
        Some(())
    }

    /// Revalidates cancellation state, active Team membership/TTL, and persisted DB status
    /// right before transmitting or resending `TeamDispatchOffer`.
    fn can_send_outgoing_offer(&self, row: &TeamDispatchRow, cancel_flag: &AtomicBool) -> bool {
        if cancel_flag.load(Ordering::Acquire) {
            return false;
        }
        if !self.dispatch_recipient_current(row) {
            return false;
        }
        matches!(
            self.load_team_dispatch(row.dispatch_id),
            Ok(Some(current))
                if matches!(
                    current.status,
                    TeamDispatchStatus::Offering | TeamDispatchStatus::QueuedOffline
                )
        )
    }

    fn attach_outgoing_dispatch_channels(
        &self,
        row: &TeamDispatchRow,
        consent_tx: Option<oneshot::Sender<TeamConsentDecision>>,
        complete_tx: oneshot::Sender<TeamCompleteAckResult>,
        allow_awaiting_consent: bool,
    ) -> Option<(Arc<AtomicBool>, Arc<Notify>, Option<TeamConsentDecision>)> {
        let dispatch_id = row.dispatch_id;
        let mut out = self
            .team_runtime
            .outgoing_dispatches
            .lock()
            .expect("outgoing dispatches lock");
        // Cancellation can remove this entry during connection setup.
        // Do not reconstruct a cancelled offer as an offline retry.
        let status_ok = matches!(
            self.load_team_dispatch(dispatch_id),
            Ok(Some(current))
                if matches!(
                    current.status,
                    TeamDispatchStatus::Offering | TeamDispatchStatus::QueuedOffline
                ) || (allow_awaiting_consent
                    && current.status == TeamDispatchStatus::AwaitingConsent)
        );
        if !status_ok {
            return None;
        }
        if let Some(st) = out.get_mut(&dispatch_id) {
            if consent_tx.is_some() {
                if st.consent_tx.as_ref().is_some_and(|tx| !tx.is_closed()) {
                    return None;
                }
                st.consent_tx = consent_tx;
            }
            st.complete_tx = Some(complete_tx);
            let pending = st.pending_decision.take();
            Some((st.cancel_flag.clone(), st.cancel_notify.clone(), pending))
        } else {
            let flag = Arc::new(AtomicBool::new(false));
            let notify = Arc::new(Notify::new());
            out.insert(
                dispatch_id,
                OutgoingDispatchState {
                    batch_id: row.batch_id.unwrap_or_default(),
                    team_circle_id: row.team_circle_id,
                    recipient_device_id: row.recipient_device_id,
                    consent_tx,
                    pending_decision: None,
                    complete_tx: Some(complete_tx),
                    cancel_flag: flag.clone(),
                    cancel_notify: notify.clone(),
                },
            );
            self.team_runtime.inflight_changed.notify_waiters();
            Some((flag, notify, None))
        }
    }

    async fn try_outgoing_team_dispatch(
        self: &Arc<Self>,
        dispatch_id: DispatchId,
        claim: TeamRetryClaim,
    ) {
        let mut stop = self.shutdown_tx.subscribe();
        if self.connectivity.stopped.load(Ordering::Acquire) {
            return;
        }
        let Ok(Some(row)) = self.load_team_dispatch(dispatch_id) else {
            return;
        };
        if !matches!(
            row.status,
            TeamDispatchStatus::Offering | TeamDispatchStatus::QueuedOffline
        ) {
            return;
        }
        if row.direction != TeamDispatchDirection::Outgoing
            || row.sender_device_id != self.device_id()
            || row.sender_user_id != self.user_identity().user_id
        {
            return;
        }
        let _ = self
            .storage
            .mark_team_dispatch_attempted(dispatch_id, now_unix_ms());
        let Some(items) = self.load_outgoing_manifest(dispatch_id, &row) else {
            return;
        };

        let recovering = row.accepted_items != 0
            || items.iter().any(|item| item.decision == TeamDispatchItemDecision::Accepted);
        let Ok(saved) = self.storage.team_consent(dispatch_id) else {
            return;
        };
        if let Some((TeamConsentDecision::Declined { reason }, _)) = &saved {
            self.finish_outgoing_decline(dispatch_id, reason.as_deref());
            return;
        }
        if recovering && self.finish_recovered_receipt(&row, &items, saved.as_ref().map(|(d, _)| d), None) {
            return;
        }
        if !recovering && saved.is_none() && self.validate_outgoing_sources(dispatch_id, &items).is_none() {
            return;
        }

        // Ensure /unisync/team/1 connection strictly keyed by (recipient_device_id, team_circle_id).
        let connect_res = tokio::select! {
            biased;
            _ = stop.recv() => return,
            res = self.ensure_team_connected(row.recipient_device_id, row.team_circle_id) => res,
        };
        if self.connectivity.stopped.load(Ordering::Acquire) {
            return;
        }
        let mut conn = match connect_res {
            Ok(conn) => conn,
            Err(_) => {
                let _ = self.transition_team_dispatch(
                    dispatch_id,
                    TeamDispatchStatus::QueuedOffline,
                    None,
                );
                return;
            }
        };

        let offer = TeamWireMessage::TeamDispatchOffer {
            team_circle_id: row.team_circle_id,
            dispatch_id,
            sender_user_id: row.sender_user_id,
            sender_user_name: row.sender_user_name.clone(),
            sender_device_id: row.sender_device_id,
            sender_device_name: row.sender_device_name.clone(),
            items: items.iter().map(|i| i.summary.clone()).collect(),
            total_bytes: row.total_bytes,
            note: row.note.clone(),
            expires_at_ms: row.expires_at_ms,
            created_at_ms: row.created_at_ms,
        };

        // Reconcile from the durable manifest and consent before consulting
        // clipboard history. Deletion never authorizes a new payload transfer.
        if recovering {
            let (cancel_flag, cancel_notify) = self.team_runtime.outgoing_dispatches
                .lock().expect("outgoing dispatches lock").get(&dispatch_id)
                .map(|st| (st.cancel_flag.clone(), st.cancel_notify.clone()))
                .unwrap_or_default();
            let Some((decision, _)) = saved.as_ref() else {
                self.fail_outgoing_dispatch(dispatch_id, "Missing saved Team decision");
                return;
            };
            // A replay can yield the only copy of a legacy receipt. Reserve
            // before requesting it, including on the first retry after boot.
            if !self.can_send_outgoing_offer(&row, &cancel_flag)
                || !self.reserve_team_receipt(dispatch_id, row.recipient_device_id)
            {
                return;
            }
            let result = tokio::select! {
                biased;
                _ = stop.recv() => return,
                _ = crate::transfer::wait_cancelled(&cancel_flag, Some(&cancel_notify)) => return,
                reply = send_team_offer_frames(&conn, &offer, Some((self, row.recipient_device_id, decision))) => reply,
            };
            if self.connectivity.stopped.load(Ordering::Acquire)
                || !self.can_send_outgoing_offer(&row, &cancel_flag)
            {
                return;
            }
            // A completion can arrive on another stream while the recovery
            // reply is in flight. It takes precedence over the ordinary ACK
            // or cancellation returned by an older peer.
            if self.finish_recovered_receipt(&row, &items, Some(decision), None) {
                return;
            }
            match result {
                // Valid recovery receipts were journaled while decoding and
                // handled above. Any remaining completion is invalid.
                Ok(TeamWireMessage::TeamDispatchCompleteAck { .. }) => {
                    self.finish_recovered_receipt(
                        &row, &items, Some(decision),
                        Some((TeamDispatchStatus::Failed, "Invalid saved Team receipt")),
                    );
                    return;
                }
                Ok(TeamWireMessage::TeamDispatchResponse {
                    dispatch_id: id,
                    decision: confirmed,
                    ..
                }) if id == dispatch_id && &confirmed == decision => {
                    // The receiver still owns the original incomplete collector.
                    if self
                        .load_outgoing_manifest(dispatch_id, &row)
                        .as_deref()
                        != Some(items.as_slice())
                    {
                        self.finish_recovered_receipt(&row, &items, Some(decision), Some((TeamDispatchStatus::Failed, "Source changed during recovery")));
                        return;
                    }
                }
                Err(TeamOfferAttemptError::ConnectionLost(_)) => {
                    self.evict_team_link(
                        row.recipient_device_id,
                        row.team_circle_id,
                        conn.stable_id(),
                    )
                    .await;
                    return;
                }
                Err(TeamOfferAttemptError::StreamFailed(_)) => return,
                Ok(TeamWireMessage::TeamDispatchCancel { dispatch_id: id, reason: Some(reason) })
                    if id == dispatch_id && reason == TEAM_RECOVERY_EXPIRED =>
                {
                    let _ = self.transition_team_dispatch(id, TeamDispatchStatus::Expired, None);
                    return;
                }
                Ok(TeamWireMessage::TeamDispatchCancel { dispatch_id: id, reason: Some(reason) })
                    if id == dispatch_id && reason == TEAM_RECOVERY_CANCELLED =>
                {
                    self.finish_recovered_receipt(
                        &row, &items, Some(decision),
                        Some((TeamDispatchStatus::Cancelled, TEAM_RECOVERY_CANCELLED)),
                    );
                    return;
                }
                Ok(TeamWireMessage::TeamDispatchOfferAck { dispatch_id: id, .. }
                    | TeamWireMessage::TeamDispatchCancel { dispatch_id: id, reason: None })
                    if id == dispatch_id =>
                {
                    // Older receivers only answer the offer, even if their
                    // original completion is in flight on a separate stream.
                    // Keep the original grants eligible for a validated ACK.
                    // Only an explicit matching recovery decision above may
                    // authorize a retransmission. Pace further probes.
                    if matches!(self.storage.defer_team_confirmation(id, now_unix_ms()), Ok(true)) {
                        self.refresh_team_receipt(id);
                    }
                    return;
                }
                Ok(_) => {
                    self.finish_recovered_receipt(
                        &row, &items, Some(decision), Some((TeamDispatchStatus::Failed, "Peer could not confirm Team delivery")),
                    );
                    return;
                }
            }
        }

        let (consent_tx, mut consent_rx) = oneshot::channel();
        let (complete_tx, complete_rx) = oneshot::channel();
        let Some((cancel_flag, cancel_notify, early_decision)) = self
            .attach_outgoing_dispatch_channels(
                &row,
                Some(consent_tx),
                complete_tx,
                false,
            )
        else {
            return;
        };
        let early_decision = saved.map(|(decision, _)| decision).or(early_decision);

        // If the recipient already sent TeamDispatchResponse while we were reconnecting,
        // clear the unused `consent_tx` and advance cleanly to consent execution.
        if let Some(decision) = early_decision {
            drop(claim);
            consent_rx.close();
            if let Some(st) = self
                .team_runtime
                .outgoing_dispatches
                .lock()
                .expect("outgoing dispatches lock")
                .get_mut(&dispatch_id)
            {
                st.consent_tx = None;
            }
            if !self.can_send_outgoing_offer(&row, &cancel_flag)
                || !matches!(
                    self.transition_team_dispatch(
                        dispatch_id,
                        TeamDispatchStatus::AwaitingConsent,
                        None,
                    ),
                    Ok(true)
                )
            {
                return;
            }
            self.execute_outgoing_dispatch_decision(
                dispatch_id,
                &row,
                &items,
                decision,
                complete_rx,
                &cancel_flag,
                &cancel_notify,
            )
            .await;
            return;
        }

        if !self.can_send_outgoing_offer(&row, &cancel_flag) {
            return;
        }

        // Step 1 & 2: Send manifest-only TeamDispatchOffer and await TeamDispatchOfferAck.
        // Review #8: Only evict & redial on transport/connection-level closure; NEVER close
        // or evict a healthy shared QUIC connection due to a single offer's stream failure.
        // Review #3: Revalidate cancellation, active membership, and DB status before every
        // offer send (including right after redial/reconnect).
        let mut offer_acked = false;
        for attempt in 0..2 {
            if self.connectivity.stopped.load(Ordering::Acquire)
                || !self.can_send_outgoing_offer(&row, &cancel_flag)
            {
                return;
            }
            let ack_res = tokio::select! {
                biased;
                _ = stop.recv() => return,
                _ = crate::transfer::wait_cancelled(&cancel_flag, Some(&cancel_notify)) => {
                    return;
                }
                res = send_team_offer_attempt(&conn, &offer) => res,
            };
            if self.connectivity.stopped.load(Ordering::Acquire) {
                return;
            }

            match ack_res {
                Ok(TeamWireMessage::TeamDispatchOfferAck { dispatch_id: id, .. })
                    if id == dispatch_id =>
                {
                    if !self.can_send_outgoing_offer(&row, &cancel_flag)
                        || !matches!(
                            self.transition_team_dispatch(
                                dispatch_id,
                                TeamDispatchStatus::AwaitingConsent,
                                None,
                            ),
                            Ok(true)
                        )
                    {
                        return;
                    }
                    offer_acked = true;
                    break;
                }
                Ok(TeamWireMessage::TeamDispatchCancel {
                    dispatch_id: id, ..
                }) if id == dispatch_id => {
                    self.fail_outgoing_dispatch(
                        dispatch_id,
                        "Peer could not resume this offer. Review and retry.",
                    );
                    return;
                }
                Err(TeamOfferAttemptError::ConnectionLost(err)) => {
                    debug!(
                        dispatch_id = %dispatch_id,
                        "team offer hit closed connection; evicting dead link: {err}"
                    );
                    self.evict_team_link(
                        row.recipient_device_id,
                        row.team_circle_id,
                        conn.stable_id(),
                    )
                    .await;
                    if attempt == 0 && self.can_send_outgoing_offer(&row, &cancel_flag) {
                        let redial = tokio::select! {
                            biased;
                            _ = stop.recv() => return,
                            _ = crate::transfer::wait_cancelled(&cancel_flag, Some(&cancel_notify)) => {
                                return;
                            }
                            res = self.ensure_team_connected(
                                row.recipient_device_id,
                                row.team_circle_id,
                            ) => res,
                        };
                        if self.connectivity.stopped.load(Ordering::Acquire) {
                            return;
                        }
                        if let Ok(fresh) = redial {
                            if !self.can_send_outgoing_offer(&row, &cancel_flag) {
                                return;
                            }
                            conn = fresh;
                            continue;
                        }
                    }
                    break;
                }
                Err(TeamOfferAttemptError::StreamFailed(err)) => {
                    debug!(
                        dispatch_id = %dispatch_id,
                        "team offer stream failed on healthy link (preserving shared connection): {err}"
                    );
                    break;
                }
                Ok(_) => {
                    break;
                }
            }
        }
        // The dispatch remains in flight, but waiting for the user's choice
        // or transferring its payload must not occupy a retry slot.
        drop(claim);
        if !offer_acked {
            // Linearization point: close `consent_rx` and clear `st.consent_tx = None` under
            // lock so no stale closed sender remains in `outgoing_dispatches` (Window A) and
            // any `TeamDispatchResponse` that already arrived while the offer stream was open
            // is recovered instead of dropped with `consent_rx` (Window B).
            consent_rx.close();
            let arrived_decision = {
                let mut out = self
                    .team_runtime
                    .outgoing_dispatches
                    .lock()
                    .expect("outgoing dispatches lock");
                if let Some(st) = out.get_mut(&dispatch_id) {
                    st.consent_tx = None;
                    consent_rx.try_recv().ok().or_else(|| st.pending_decision.take())
                } else {
                    consent_rx.try_recv().ok()
                }
            };
            if self.connectivity.stopped.load(Ordering::Acquire)
                || !self.can_send_outgoing_offer(&row, &cancel_flag)
            {
                return;
            }
            if let Some(decision) = arrived_decision {
                if matches!(
                    self.transition_team_dispatch(
                        dispatch_id,
                        TeamDispatchStatus::AwaitingConsent,
                        None,
                    ),
                    Ok(true)
                ) {
                    self.execute_outgoing_dispatch_decision(
                        dispatch_id,
                        &row,
                        &items,
                        decision,
                        complete_rx,
                        &cancel_flag,
                        &cancel_notify,
                    )
                    .await;
                }
                return;
            }
            let _ = self.transition_team_dispatch(
                dispatch_id,
                TeamDispatchStatus::QueuedOffline,
                Some("peer did not acknowledge offer"),
            );
            return;
        }

        // Acknowledged offers live in the database. Release the task and its
        // source records for an unlimited wait. A decision which raced the
        // close either reached this channel or returns to the response handler.
        if row.expires_at_ms.is_none() {
            let arrived = {
                let mut out = self.team_runtime.outgoing_dispatches.lock().expect("outgoing dispatches lock");
                consent_rx.close();
                let arrived = consent_rx.try_recv().ok().or_else(|| {
                    out.get_mut(&dispatch_id).and_then(|st| st.pending_decision.take())
                });
                if arrived.is_none() {
                    out.remove(&dispatch_id);
                }
                arrived
            };
            if let Some(decision) = arrived {
                self.execute_outgoing_dispatch_decision(
                    dispatch_id, &row, &items, decision, complete_rx, &cancel_flag, &cancel_notify,
                ).await;
            }
            return;
        }

        // Step 3: Await the recipient on a finite offer until the durable TTL sweep.
        let consent_res = tokio::select! {
            biased;
            _ = stop.recv() => {
                consent_rx.close();
                if let Some(st) = self
                    .team_runtime
                    .outgoing_dispatches
                    .lock()
                    .expect("outgoing dispatches lock")
                    .get_mut(&dispatch_id)
                {
                    st.consent_tx = None;
                }
                return;
            }
            // The persisted deadline is shared with the recipient. The expiry
            // sweep cancels this waiter, including offers with no fixed TTL
            // whose Team itself expires. Never race a separate local timer.
            _ = crate::transfer::wait_cancelled(&cancel_flag, Some(&cancel_notify)) => return,
            res = &mut consent_rx => res,
        };
        if self.connectivity.stopped.load(Ordering::Acquire) {
            return;
        }
        let decision = match consent_res {
            Ok(d) => d,
            Err(_) => {
                // Cancellation owns the terminal state. Dropping its sender also
                // wakes this waiter and must not erase a newer status or reason.
                if !cancel_flag.load(Ordering::Acquire) {
                    self.fail_outgoing_dispatch(dispatch_id, "Consent channel closed");
                }
                return;
            }
        };

        self.execute_outgoing_dispatch_decision(
            dispatch_id,
            &row,
            &items,
            decision,
            complete_rx,
            &cancel_flag,
            &cancel_notify,
        )
        .await;
    }

    /// PRO-124 Item 5: Resumes an outgoing dispatch when `TeamDispatchResponse` arrives after a
    /// sender restart or lost ACK (when no live `try_outgoing_team_dispatch` task owns `consent_tx`).
    async fn resume_outgoing_dispatch_after_response(
        self: &Arc<Self>,
        dispatch_id: DispatchId,
        from_peer: DeviceId,
        team_circle_id: TeamCircleId,
        mut decision: TeamConsentDecision,
    ) {
        // Acquire `inflight` under the global `(outgoing_dispatches, inflight_outgoing_dispatches)`
        // lock order, never dropping `decision` if an open `consent_tx` closes concurrently.
        let decision = loop {
            enum AcquireStep {
                Acquired(TeamConsentDecision),
                Send(oneshot::Sender<TeamConsentDecision>, TeamConsentDecision),
                Buffered,
                Wait(TeamConsentDecision),
            }
            // Register before inspecting ownership to avoid missing a release.
            let changed = self.team_runtime.inflight_changed.notified();
            let step = {
                let mut out = self
                    .team_runtime
                    .outgoing_dispatches
                    .lock()
                    .expect("outgoing dispatches lock");
                let mut inflight = self
                    .team_runtime
                    .inflight_outgoing_dispatches
                    .lock()
                    .expect("inflight dispatches lock");
                if inflight.insert(dispatch_id) {
                    AcquireStep::Acquired(decision)
                } else if let Some(st) = out.get_mut(&dispatch_id).filter(|st| {
                    st.team_circle_id == team_circle_id && st.recipient_device_id == from_peer
                }) {
                    if st.consent_tx.as_ref().is_some_and(|tx| tx.is_closed()) {
                        st.consent_tx = None;
                    }
                    if let Some(tx) = st.consent_tx.take() {
                        AcquireStep::Send(tx, decision)
                    } else {
                        st.pending_decision = Some(decision);
                        AcquireStep::Buffered
                    }
                } else {
                    AcquireStep::Wait(decision)
                }
            };
            match step {
                AcquireStep::Acquired(dec) => break dec,
                AcquireStep::Buffered => return,
                AcquireStep::Send(tx, dec) => match tx.send(dec) {
                    Ok(()) => return,
                    Err(unsent) => decision = unsent,
                },
                AcquireStep::Wait(dec) => {
                    if self.connectivity.stopped.load(Ordering::Acquire)
                        || self.dispatch_finished(dispatch_id)
                    {
                        return;
                    }
                    decision = dec;
                    changed.await;
                }
            }
        };
        struct InflightGuard<'a>(&'a TeamRuntime, DispatchId);
        impl Drop for InflightGuard<'_> {
            fn drop(&mut self) {
                if let Ok(mut out) = self.0.outgoing_dispatches.lock() {
                    if let Some(st) = out.get_mut(&self.1) {
                        if st.consent_tx.as_ref().is_some_and(|tx| tx.is_closed()) {
                            st.consent_tx = None;
                        }
                    }
                    if let Ok(mut set) = self.0.inflight_outgoing_dispatches.lock() {
                        set.remove(&self.1);
                    }
                } else if let Ok(mut set) = self.0.inflight_outgoing_dispatches.lock() {
                    set.remove(&self.1);
                }
                self.0.inflight_changed.notify_waiters();
            }
        }
        let _inflight = InflightGuard(&self.team_runtime, dispatch_id);
        let _attempt = ReceiptAttempt(&self.team_runtime.unstaged_receipts, dispatch_id);

        let Ok(Some(row)) = self.load_team_dispatch(dispatch_id) else {
            return;
        };
        if row.direction != TeamDispatchDirection::Outgoing
            || row.team_circle_id != team_circle_id
            || row.recipient_device_id != from_peer
            || !matches!(
                row.status,
                TeamDispatchStatus::Offering
                    | TeamDispatchStatus::QueuedOffline
                    | TeamDispatchStatus::AwaitingConsent
            )
        {
            return;
        }
        // An independent consent frame is enough for the initial offer.
        // After a grant it can only be a duplicate. Resume exclusively via
        // the bound recovery exchange, after checking for a late receipt.
        if row.accepted_items != 0
            || !self.dispatch_recipient_current(&row)
            || self.unstaged_receipt(dispatch_id).is_some()
            || !matches!(self.storage.pending_team_receipt(dispatch_id), Ok(None))
        {
            return;
        }
        if let TeamConsentDecision::Declined { reason } = &decision {
            self.finish_outgoing_decline(dispatch_id, reason.as_deref());
            return;
        }
        let Some(items) = self.load_outgoing_manifest(dispatch_id, &row) else {
            return;
        };
        if matches!(
            row.status,
            TeamDispatchStatus::Offering | TeamDispatchStatus::QueuedOffline
        ) && !matches!(
            self.transition_team_dispatch(
                dispatch_id,
                TeamDispatchStatus::AwaitingConsent,
                None,
            ),
            Ok(true)
        ) {
            return;
        }

        let (complete_tx, complete_rx) = oneshot::channel();
        let Some((cancel_flag, cancel_notify, _)) =
            self.attach_outgoing_dispatch_channels(&row, None, complete_tx, true)
        else {
            return;
        };

        self.execute_outgoing_dispatch_decision(
            dispatch_id,
            &row,
            &items,
            decision,
            complete_rx,
            &cancel_flag,
            &cancel_notify,
        )
        .await;

        if self.dispatch_finished(dispatch_id) {
            let mut out = self
                .team_runtime
                .outgoing_dispatches
                .lock()
                .expect("outgoing dispatches lock");
            if let Some(st) = out.remove(&dispatch_id) {
                st.cancel_flag.store(true, Ordering::Release);
                st.cancel_notify.notify_waiters();
            }
        }
    }

    fn finish_outgoing_decline(&self, id: DispatchId, reason: Option<&str>) {
        if matches!(self.storage.decline_outgoing_dispatch(id, reason, now_unix_ms()), Ok(true)) {
            self.refresh_team_receipt(id);
            self.team_runtime.outgoing_dispatches.lock().expect("outgoing dispatches lock").remove(&id);
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_outgoing_dispatch_decision(
        self: &Arc<Self>,
        dispatch_id: DispatchId,
        row: &TeamDispatchRow,
        items: &[TeamDispatchItemRow],
        decision: TeamConsentDecision,
        complete_rx: oneshot::Receiver<TeamCompleteAckResult>,
        cancel_flag: &AtomicBool,
        cancel_notify: &Notify,
    ) {
        if cancel_flag.load(Ordering::Acquire) || !self.dispatch_recipient_current(row) {
            return;
        }

        let recovery = (row.accepted_items != 0).then(|| decision.clone());
        let accepted_indices: HashSet<u32> = match decision {
            TeamConsentDecision::Declined { reason } => {
                self.finish_outgoing_decline(dispatch_id, reason.as_deref());
                return;
            }
            TeamConsentDecision::AcceptAll => items.iter().map(|i| i.item_index).collect(),
            TeamConsentDecision::AcceptSubset { accepted_indices } => {
                accepted_indices.into_iter().collect()
            }
        };

        if accepted_indices.is_empty() {
            let _ = self.transition_team_dispatch(
                dispatch_id,
                TeamDispatchStatus::Declined,
                Some("no items accepted"),
            );
            return;
        }

        if items
            .iter()
            .filter(|item| accepted_indices.contains(&item.item_index))
            .count()
            != accepted_indices.len()
        {
            self.fail_outgoing_dispatch(dispatch_id, "Invalid Team selection");
            return;
        }

        // Consent can outlive the original connection. Reconnect before
        // reading the payload, so edits during the dial are visible too.
        let Ok(live_conn) = self
            .ensure_team_connected(row.recipient_device_id, row.team_circle_id)
            .await
        else {
            // The saved consent is retried by the queue without a new offer.
            return;
        };
        if cancel_flag.load(Ordering::Acquire)
            || !self.dispatch_recipient_current(row)
            || self.connectivity.stopped.load(Ordering::Acquire)
        {
            return;
        }

        if !self.reserve_team_receipt(dispatch_id, row.recipient_device_id) {
            if recovery.is_some() {
                self.finish_recovered_receipt(row, items, recovery.as_ref(), None);
            }
            // Leave consent durable and let the regular retry sweep resume it.
            return;
        }
        let accepted_count = accepted_indices.len() as u32;
        // Read the selected records at consent, under the same SQL snapshot
        // as the grants. No payload is retained while the offer is pending.
        let selected: Vec<_> = items.iter()
            .filter(|item| accepted_indices.contains(&item.item_index))
            .map(|item| (item.item_index, item.team_item_id))
            .collect();
        let storage = self.storage.clone();
        let spaces = self.spaces_runtime.clone();
        let result = tokio::task::spawn_blocking(move || {
            // Use the same Spaces -> database order as persist_work_safe.
            // A change queued before this worker starts must win the grant.
            let policy = spaces.state.read().expect("spaces lock");
            let mut payloads = Vec::with_capacity(selected.len());
            let mut jobs = Vec::new();
            let granted = storage.begin_team_stream(
                dispatch_id, &selected, policy.work_safe,
                |index, team_item_id, record| {
                    let payload = build_sanitized_team_payload(index, team_item_id, record);
                    let digest = team_payload_digest(&payload).ok()?;
                    payloads.push(payload);
                    let (primary, slices) = extract_planned_blobs(record);
                    for slice in slices {
                        jobs.push((index, primary.unwrap_or(slice.blob_hash), slice));
                    }
                    Some(digest)
                },
            );
            (granted, payloads, jobs)
        }).await;
        let Ok((granted, payloads, blob_jobs)) = result else { return };
        // The original stream can finish while the blocking worker waits
        // for the Spaces lock or reloads the selected records. A receipt
        // outranks both a stale source error and another transmission.
        if recovery.is_some() && self.finish_recovered_receipt(row, items, recovery.as_ref(), None) {
            return;
        }
        match granted {
            Ok(TeamStreamGrant::Granted) => self.refresh_team_receipt(dispatch_id),
            Ok(TeamStreamGrant::Inactive) => return,
            Ok(TeamStreamGrant::Expired) => {
                let _ = self.transition_team_dispatch(dispatch_id, TeamDispatchStatus::Expired, None);
                return;
            }
            Ok(TeamStreamGrant::PayloadChanged) => {
                if !self.dispatch_recipient_current(row) {
                    return;
                }
                let reason = match self.storage.has_team_payload_bindings(dispatch_id) {
                    Ok(false) => "Offer predates this upgrade. Review and send again.",
                    Ok(true) => "Team payload changed. Review and send again.",
                    Err(_) => return,
                };
                self.finish_recovered_receipt(
                    row, items, recovery.as_ref(), Some((TeamDispatchStatus::Failed, reason)),
                );
                if self.load_team_dispatch(dispatch_id).ok().flatten()
                    .is_some_and(|r| r.status == TeamDispatchStatus::Failed)
                {
                    self.schedule_team_retry(dispatch_id, TeamRetryKind::Closure, row.recipient_device_id);
                }
                return;
            }
            Err(err) => {
                // The durable consent is intact. The periodic worker can
                // resume this decision after the current owner drops.
                warn!(%dispatch_id, "Could not commit Team grants: {err}");
                return;
            }
        }

        if cancel_flag.load(Ordering::Acquire)
            || !self.dispatch_recipient_current(row)
            || self.connectivity.stopped.load(Ordering::Acquire)
        {
            return;
        }

        let inline_msg = TeamWireMessage::TeamDispatchInlineBatch {
            dispatch_id,
            payloads,
        };
        let inline_res = timeout(TEAM_HANDSHAKE_TIMEOUT, async {
            let (mut send, mut recv) = live_conn
                .open_bi()
                .await
                .map_err(|e| NetworkError::Quic(e.to_string()))?;
            let _ = send.set_priority(crate::transfer::STREAM_PRIORITY_URGENT);
            write_team_wire_message(&mut send, &inline_msg).await?;
            send.finish()
                .map_err(|e| NetworkError::Quic(e.to_string()))?;
            // A reset can indicate expiry in transit, independently of a
            // manifest mismatch. Do not tell the sender to edit a valid item.
            match recv.read_to_end(64).await {
                Ok(_) => Ok(InlineReply::Received),
                Err(quinn::ReadToEndError::Read(quinn::ReadError::Reset(code)))
                    if code == TEAM_DISPATCH_EXPIRED.into() => Ok(InlineReply::Expired),
                Err(quinn::ReadToEndError::Read(quinn::ReadError::Reset(code)))
                    if code == TEAM_DISPATCH_CLOSED.into() => Ok(InlineReply::Incompatible),
                Err(err) => Err(NetworkError::Quic(err.to_string())),
            }
        })
        .await;
        if matches!(inline_res, Ok(Ok(InlineReply::Expired))) {
            let _ = self.transition_team_dispatch(dispatch_id, TeamDispatchStatus::Expired, None);
            return;
        }
        if matches!(inline_res, Ok(Ok(InlineReply::Incompatible))) {
            if self.dispatch_recipient_current(row) {
                self.fail_outgoing_dispatch(dispatch_id, "Team manifest changed. Review and send again.");
            }
            return;
        }
        if let Ok(Err(NetworkError::Protocol(err))) = &inline_res {
            self.fail_outgoing_dispatch(dispatch_id, &err.to_string());
            return;
        }
        if !matches!(inline_res, Ok(Ok(InlineReply::Received))) {
            // A lost FIN can mean a committed text-only batch. Reconcile first
            // instead of blindly sending the payload again after redial.
            if live_conn.close_reason().is_some() {
                self.evict_team_link(
                    row.recipient_device_id,
                    row.team_circle_id,
                    live_conn.stable_id(),
                )
                .await;
            }
            self.retry_interrupted_team_stream(row);
            return;
        }

        // Step 5: Capability-gated blob streaming ONLY for explicitly authorized blobs!
        // Always re-acquire a live Team connection before calling `stream_authorized_team_blob`.
        let mut transferred_bytes = 0u64;
        for (item_index, primary_item_blob_hash, slice) in blob_jobs {
            if cancel_flag.load(Ordering::Acquire) {
                return;
            }
            let authorized = self
                .storage
                .authorize_team_blob_pull(
                    dispatch_id,
                    row.recipient_device_id,
                    &primary_item_blob_hash,
                    now_unix_ms(),
                )
                .unwrap_or(false);
            if !authorized {
                self.fail_outgoing_dispatch(
                    dispatch_id,
                    "capability grant denied or revoked before blob streaming",
                );
                return;
            }
            let blob_conn = match self
                .ensure_team_connected(row.recipient_device_id, row.team_circle_id)
                .await
            {
                Ok(c) => c,
                Err(_) => {
                    self.retry_interrupted_team_stream(row);
                    return;
                }
            };
            if let Err(err) = self
                .stream_authorized_team_blob(
                    &blob_conn,
                    dispatch_id,
                    item_index,
                    &slice,
                    cancel_flag,
                    cancel_notify,
                )
                .await
            {
                if matches!(err, EngineError::Network(_)) {
                    self.retry_interrupted_team_stream(row);
                } else {
                    self.fail_outgoing_dispatch(dispatch_id, &err.to_string());
                }
                return;
            }
            transferred_bytes = transferred_bytes.saturating_add(slice.size_bytes);
            if !matches!(
                self.storage.update_team_dispatch_progress(
                    dispatch_id,
                    accepted_count,
                    transferred_bytes,
                    now_unix_ms(),
                ),
                Ok(true)
            ) {
                return;
            }
            self.refresh_team_receipt(dispatch_id);
        }

        // Step 6: Await recipient's BLAKE3-256 verification receipt (`TeamDispatchCompleteAck`).
        let mut stop = self.shutdown_tx.subscribe();
        if self.connectivity.stopped.load(Ordering::Acquire) {
            return;
        }
        let ack_res = tokio::select! {
            biased;
            _ = stop.recv() => return,
            res = timeout(TEAM_COMPLETE_ACK_TIMEOUT, complete_rx) => res,
        };
        if self.connectivity.stopped.load(Ordering::Acquire) {
            return;
        }
        match ack_res {
            Ok(Ok(ack)) if ack.ok => {
                if ack.verified_items.len() != accepted_indices.len()
                    || compute_aggregate_blake3(&ack.verified_items) != ack.aggregate_blake3
                {
                    self.fail_outgoing_dispatch(
                        dispatch_id,
                        "Incomplete Team verification receipt",
                    );
                    return;
                }
                self.commit_outgoing_receipt(
                    row,
                    &ack.verified_items,
                    &ack.aggregate_blake3,
                    items,
                );
            }
            Ok(Ok(ack)) => {
                self.fail_outgoing_dispatch(
                    dispatch_id,
                    ack.error
                        .as_deref()
                        .unwrap_or("recipient verification failed"),
                );
            }
            _ => {
                if !cancel_flag.load(Ordering::Acquire) {
                    self.retry_interrupted_team_stream(row);
                }
            }
        }
    }

    fn retry_interrupted_team_stream(&self, row: &TeamDispatchRow) {
        if !self.connectivity.stopped.load(Ordering::Acquire)
            && self.dispatch_recipient_current(row)
            && matches!(
                self.storage
                    .retry_team_stream(row.dispatch_id, now_unix_ms()),
                Ok(true)
            )
        {
            self.refresh_team_receipt(row.dispatch_id);
        }
    }

    // The attempt guard releases unused reservations. A verified digest
    // awaiting a successful journal write keeps its slot across retries.
    fn reserve_team_receipt(&self, id: DispatchId, peer: DeviceId) -> bool {
        let mut entries = self.team_runtime.unstaged_receipts.lock().expect("receipt queue");
        if !matches!(self.storage.pending_team_receipt(id), Ok(None)) {
            return false;
        }
        if let Some(slot) = entries.get(&id) {
            return slot.peer == peer && slot.digest.is_none();
        }
        if entries.len() >= TEAM_RECEIPT_CAPACITY
            || entries.values().filter(|slot| slot.peer == peer).count() >= TEAM_RECEIPTS_PER_PEER
        {
            return false;
        }
        entries.insert(id, ReceiptSlot { peer, digest: None });
        true
    }

    /// Resolve a staged receipt or defer until local storage recovers. When
    /// processing a terminal recovery reply, serialize the check and failure
    /// transition with stage_verified_digest. No network waits under this lock.
    fn finish_recovered_receipt(
        &self,
        row: &TeamDispatchRow,
        items: &[TeamDispatchItemRow],
        decision: Option<&TeamConsentDecision>,
        terminal: Option<(TeamDispatchStatus, &str)>,
    ) -> bool {
        let id = row.dispatch_id;
        let aggregate = {
            let mut entries = self.team_runtime.unstaged_receipts.lock().expect("receipt queue");
            if let Some((digest, verified_at)) = entries.get(&id).and_then(|slot| slot.digest) {
                if !matches!(self.storage.remember_team_receipt(id, &digest, verified_at), Ok(true)) {
                    return true;
                }
                entries.remove(&id);
            }
            match self.storage.pending_team_receipt(id) {
                Ok(Some(aggregate)) => aggregate,
                Err(_) => return true,
                Ok(None) => {
                    if let Some((status, reason)) = terminal {
                        if matches!(self.transition_team_dispatch(id, status, Some(reason)), Ok(true)) {
                            entries.remove(&id);
                        }
                        return true;
                    }
                    return false;
                }
            }
        };
        let verified: Vec<_> = items.iter()
            .filter(|item| item.decision == TeamDispatchItemDecision::Accepted)
            .map(|item| (item.item_index, item.content_hash))
            .collect();
        if !decision.is_some_and(|d| matches_saved_receipt(row, items, d, &verified, aggregate)) {
            self.fail_outgoing_dispatch(id, "Invalid saved Team receipt");
        } else {
            // Finalize the saved receipt directly. Never reopen blob grants.
            self.commit_outgoing_receipt(row, &verified, &aggregate, items);
        }
        true
    }

    fn unstaged_receipt(&self, id: DispatchId) -> Option<[u8; 32]> {
        self.team_runtime.unstaged_receipts.lock().expect("receipt queue")
            .get(&id).and_then(|slot| slot.digest.map(|(digest, _)| digest))
    }

    fn stage_verified_digest(&self, id: DispatchId, peer: DeviceId, digest: [u8; 32]) -> Result<bool, EngineError> {
        let mut entries = self.team_runtime.unstaged_receipts.lock().expect("receipt queue");
        let verified_at = entries.get(&id).and_then(|slot| slot.digest)
            .map_or_else(now_unix_ms, |(_, at)| at);
        let mut result = self.storage.remember_team_receipt(id, &digest, verified_at);
        // A delayed ACK may arrive after the attempt released its slot.
        // Give it one immediate retry if there is no active reservation.
        if result.is_err() && !entries.contains_key(&id) {
            result = self.storage.remember_team_receipt(id, &digest, verified_at);
        }
        if result.is_ok() {
            entries.remove(&id);
        } else if let Some(slot) = entries.get_mut(&id) {
            slot.digest = Some((digest, verified_at));
        } else if entries.len() < TEAM_RECEIPT_CAPACITY + TEAM_RECEIPTS_PER_PEER {
            // Keep bounded headroom for late completions even if all
            // ordinary reservations are in use. Never evict a live grant.
            entries.insert(id, ReceiptSlot { peer, digest: Some((digest, verified_at)) });
        }
        Ok(result?)
    }

    // Validate the peer, selection and hashes before recording the aggregate
    // in its own transaction. Only a durable receipt earns a stream FIN.
    fn stage_outgoing_receipt(
        &self, id: DispatchId, team: TeamCircleId, peer: DeviceId,
        verified: &[(u32, [u8; 32])], aggregate: &[u8; 32],
    ) -> Result<bool, EngineError> {
        let Some(row) = self.load_team_dispatch(id)? else { return Ok(false) };
        if row.direction != TeamDispatchDirection::Outgoing || row.team_circle_id != team
            || row.recipient_device_id != peer || row.sender_device_id != self.device_id()
        {
            return Ok(false);
        }
        if row.status == TeamDispatchStatus::AcceptedVerified {
            return Ok(row.aggregate_blake3.as_ref() == Some(aggregate));
        }
        let Some((decision, _)) = self.storage.team_consent(id)? else { return Ok(false) };
        let items = self.storage.list_dispatch_items(id)?;
        if !valid_team_manifest(&row, &items)
            || !matches_saved_receipt(&row, &items, &decision, verified, *aggregate)
        {
            return Ok(false);
        }
        if !self.dispatch_recipient_current(&row) {
            return Ok(false);
        }
        let result = self.stage_verified_digest(id, peer, *aggregate);
        if result.is_err() {
            // Release the waiting owner into the normal offline retry lane
            // immediately. Do not wait for another ACK or a network timeout.
            if let Some(st) = self.team_runtime.outgoing_dispatches.lock()
                .expect("outgoing dispatches lock").get_mut(&id)
            {
                st.complete_tx.take();
            }
        }
        result
    }

    fn commit_outgoing_receipt(
        &self,
        row: &TeamDispatchRow,
        verified_items: &[(u32, [u8; 32])],
        aggregate: &[u8; 32],
        items: &[TeamDispatchItemRow],
    ) {
        // Admission already checked the dispatch deadline. A timely receipt
        // can finish after expiry, but cannot override revocation or closure.
        if !self.team_peer_active(row.team_circle_id, row.recipient_user_id, row.recipient_device_id) {
            return;
        }
        let transferred_bytes = verified_items.iter()
            .filter_map(|(index, _)| items.get(*index as usize))
            .fold(0u64, |bytes, item| bytes.saturating_add(item.total_size_bytes));
        match self.storage.complete_team_dispatch_verified(
            row.dispatch_id,
            verified_items,
            transferred_bytes,
            aggregate,
            now_unix_ms(),
            None,
        ) {
            Ok(true) => self.refresh_team_receipt(row.dispatch_id),
            Ok(false) => (), // Cancellation or expiry already won.
            Err(crate::storage::StorageError::Sqlite(err)) => {
                // The local receipt survives this rollback. Retry without
                // requiring a second delivery or a receiver upgrade.
                warn!("Could not save Team receipt: {err}");
                self.retry_interrupted_team_stream(row);
            }
            Err(_) => {
                self.fail_outgoing_dispatch(row.dispatch_id, "Invalid Team verification receipt")
            }
        }
    }

    async fn stream_authorized_team_blob(
        &self,
        conn: &quinn::Connection,
        dispatch_id: DispatchId,
        item_index: u32,
        slice: &PlannedBlobSlice,
        cancel_flag: &AtomicBool,
        cancel_notify: &Notify,
    ) -> Result<(), EngineError> {
        const TEAM_BLOB_IO_TIMEOUT: Duration = Duration::from_secs(30);
        let (mut send, mut recv) = timeout(TEAM_BLOB_IO_TIMEOUT, conn.open_bi())
            .await
            .map_err(|_| NetworkError::Quic("team blob open_bi timed out".into()))?
            .map_err(|e| NetworkError::Quic(e.to_string()))?;

        let open_msg = TeamWireMessage::TeamDispatchStreamOpen {
            dispatch_id,
            item_index,
            file_index: slice.file_index,
            blob_hash: slice.blob_hash,
            start_offset: 0,
            expected_remaining_bytes: slice.size_bytes,
        };
        timeout(TEAM_BLOB_IO_TIMEOUT, write_team_wire_message(&mut send, &open_msg))
            .await
            .map_err(|_| NetworkError::Quic("team blob header write timed out".into()))??;
        // Deprioritize multi-MB bulk chunks below urgent Team offers/cancels/epochs.
        let _ = send.set_priority(crate::transfer::STREAM_PRIORITY_BULK);

        let store = self.blob_store.clone();
        let ref_paths = self.storage.local_ref_paths(&slice.blob_hash)?;
        let blob_hash = slice.blob_hash;
        let expected_size = slice.size_bytes;

        let mut offset = 0u64;
        let mut hasher = blake3::Hasher::new();
        while offset < expected_size {
            if cancel_flag.load(Ordering::Acquire) {
                return Err(EngineError::State("dispatch cancelled".into()));
            }
            let chunk_len = (expected_size - offset).min(STREAM_CHUNK_SIZE as u64) as u32;
            let store_c = store.clone();
            let paths_c = ref_paths.clone();
            let chunk_res = tokio::task::spawn_blocking(move || {
                let mut res = store_c.read_chunk(&blob_hash, None, offset, chunk_len);
                for p in &paths_c {
                    if res.is_ok() {
                        break;
                    }
                    res = store_c.read_chunk(&blob_hash, Some(p), offset, chunk_len);
                }
                res
            })
            .await
            .map_err(|e| EngineError::State(e.to_string()))??;
            let (data, _, _) = chunk_res;
            if data.is_empty() {
                break;
            }
            hasher.update(&data);
            let write_fut = timeout(TEAM_BLOB_IO_TIMEOUT, async {
                send.write_all(&(data.len() as u32).to_be_bytes())
                    .await
                    .map_err(|e| NetworkError::Quic(e.to_string()))?;
                send.write_all(&data)
                    .await
                    .map_err(|e| NetworkError::Quic(e.to_string()))
            });
            tokio::select! {
                biased;
                _ = crate::transfer::wait_cancelled(cancel_flag, Some(cancel_notify)) => {
                    return Err(EngineError::State("dispatch cancelled".into()));
                }
                res = write_fut => {
                    res.map_err(|_| NetworkError::Quic("team blob write timed out".into()))??;
                }
            }
            offset = offset.saturating_add(data.len() as u64);
        }

        // Terminator 0u32 followed by BLAKE3 verification frame.
        let computed = *hasher.finalize().as_bytes();
        timeout(TEAM_BLOB_IO_TIMEOUT, async {
            send.write_all(&0u32.to_be_bytes())
                .await
                .map_err(|e| NetworkError::Quic(e.to_string()))?;
            write_team_wire_message(
                &mut send,
                &TeamWireMessage::TeamDispatchStreamComplete {
                    dispatch_id,
                    item_index,
                    file_index: slice.file_index,
                    blake3_hash: computed,
                    full_blob_hash: true,
                },
            )
            .await
        })
        .await
        .map_err(|_| NetworkError::Quic("team blob finish timed out".into()))??;
        send.finish().map_err(|e| NetworkError::Quic(e.to_string()))?;
        timeout(Duration::from_secs(10), recv.read_to_end(64))
            .await
            .map_err(|_| NetworkError::Quic("Team blob ACK timed out".into()))?
            .map_err(|e| NetworkError::Quic(e.to_string()))?;
        Ok(())
    }

    fn fail_outgoing_dispatch(&self, dispatch_id: DispatchId, reason: &str) {
        let _ = self.transition_team_dispatch(dispatch_id, TeamDispatchStatus::Failed, Some(reason));
    }

    fn transition_team_dispatch(
        &self,
        dispatch_id: DispatchId,
        status: TeamDispatchStatus,
        reason: Option<&str>,
    ) -> Result<bool, EngineError> {
        let changed = {
            // Serialize the on-demand deadline check with receipt admission,
            // just as in the periodic sweep. Cancellation still wins.
            let entries = (status == TeamDispatchStatus::Expired).then(|| {
                self.team_runtime.unstaged_receipts.lock().expect("receipt queue")
            });
            if entries.as_ref().and_then(|q| q.get(&dispatch_id)).is_some_and(|slot| slot.digest.is_some()) {
                return Ok(false);
            }
            self.storage.update_team_dispatch_status(dispatch_id, status, reason, now_unix_ms())?
        };
        if changed {
            self.refresh_team_receipt(dispatch_id);
        }
        Ok(changed)
    }

    fn refresh_team_receipt(&self, dispatch_id: DispatchId) {
        // Read back the committed row while serializing receipt updates. The
        // callback that acquired this lock last may have committed first.
        let mut receipts = self.team_runtime.batch_receipts.lock().expect("batch receipts lock");
        let Ok(Some(row)) = self.storage.get_team_dispatch(dispatch_id) else {
            return;
        };
        let Some(batch) = row.batch_id.and_then(|id| receipts.get_mut(&id)) else {
            return;
        };
        let Some(dev) = batch.device_receipts.iter_mut().find(|d| d.dispatch_id == dispatch_id) else {
            return;
        };
        dev.status = row.status;
        dev.accepted_item_count = row.accepted_items;
        dev.transferred_bytes = row.transferred_bytes.min(dev.total_bytes);
        dev.blake3_receipt = row.aggregate_blake3.map(hex::encode);
        dev.error = row.error_reason;
        dev.updated_at_ms = row.updated_at_ms;
        let _ = self.events.send(EngineEvent::TeamReceiptUpdated(batch.clone()));
    }

    /// Cancels an active or queued outgoing/incoming Team dispatch immediately on both sides.
    pub async fn cancel_team_dispatch(
        self: &Arc<Self>,
        dispatch_id: DispatchId,
    ) -> Result<(), EngineError> {
        self.cancel_team_dispatch_as(dispatch_id, "cancelled by user").await
    }

    async fn cancel_team_dispatch_as(
        self: &Arc<Self>,
        dispatch_id: DispatchId,
        reason: &str,
    ) -> Result<(), EngineError> {
        if !self.transition_team_dispatch(
            dispatch_id, TeamDispatchStatus::Cancelled, Some(reason),
        )? {
            return Err(EngineError::State("Team dispatch is no longer active".into()));
        }
        let peer_target = {
            let mut out = self
                .team_runtime
                .outgoing_dispatches
                .lock()
                .expect("outgoing dispatches lock");
            if let Some(st) = out.remove(&dispatch_id) {
                st.cancel_flag.store(true, Ordering::Release);
                st.cancel_notify.notify_waiters();
                Some((st.recipient_device_id, st.team_circle_id))
            } else {
                None
            }
        };
        let offer_removed = self
            .team_runtime
            .pending_incoming_offers
            .lock()
            .expect("pending offers lock")
            .remove(&dispatch_id);
        self.team_runtime
            .incoming_collectors
            .lock()
            .expect("incoming collectors lock")
            .remove(&dispatch_id);
        self.request_team_file_cleanup();

        let cancel_msg = TeamWireMessage::TeamDispatchCancel {
            dispatch_id,
            reason: Some(reason.into()),
        };
        if offer_removed.is_some() {
            let _ = self.events.send(EngineEvent::TeamCirclesChanged);
        }
        if let Some((peer_id, tid)) = peer_target {
            // Kept for the next connection when this one does not get through.
            if self.send_team_message_to_peer(peer_id, tid, &cancel_msg).await.is_ok() {
                self.storage.confirm_team_closure(dispatch_id)?;
            }
        } else if let Some(offer) = offer_removed {
            let _ = self
                .send_team_message_to_peer(
                    offer.snapshot.sender_device_id,
                    offer.snapshot.team_circle_id,
                    &cancel_msg,
                )
                .await;
        } else if let Ok(Some(row)) = self.load_team_dispatch(dispatch_id) {
            let target = match row.direction {
                TeamDispatchDirection::Outgoing => row.recipient_device_id,
                TeamDispatchDirection::Incoming => row.sender_device_id,
            };
            let _ = self
                .send_team_message_to_peer(target, row.team_circle_id, &cancel_msg)
                .await;
        }
        Ok(())
    }

    // An offer can outlive its TTL or the recipient's membership while we wait
    // for the network. Do not rely on the periodic expiry sweep to run first.
    fn dispatch_recipient_current(&self, row: &TeamDispatchRow) -> bool {
        if row.expires_at_ms.is_some_and(|deadline| deadline <= now_unix_ms()) {
            let _ = self.transition_team_dispatch(row.dispatch_id, TeamDispatchStatus::Expired, None);
            return false;
        }
        if !self.team_peer_active(row.team_circle_id, row.recipient_user_id, row.recipient_device_id) {
            let _ = self.transition_team_dispatch(
                row.dispatch_id, TeamDispatchStatus::Cancelled, Some("Team membership changed"),
            );
            return false;
        }
        true
    }

    fn team_peer_active(&self, team: TeamCircleId, user: UserId, device: DeviceId) -> bool {
        let circles = self.team_circles.read().expect("team_circles lock");
        self.team_peer_active_in(&circles, team, user, device)
    }

    fn team_peer_active_in(
        &self,
        circles: &TeamCircleRegistry,
        team: TeamCircleId,
        user: UserId,
        device: DeviceId,
    ) -> bool {
        circles.get(&team).is_some_and(|circle| {
            !circle.is_dissolved() && circle.is_active_device(&self.device_id())
                && circle.policy().expires_at_ms.is_none_or(|exp| exp > now_unix_ms())
                && circle.find_device(&device).is_some_and(|(member, _)| member.profile.user_id == user)
        })
    }

    fn team_offer_current(&self, offer: &TeamArrivalOfferSnapshot) -> bool {
        offer.expires_at_ms.is_none_or(|exp| exp > now_unix_ms())
            && self.team_peer_active(offer.team_circle_id, offer.sender_user_id, offer.sender_device_id)
    }

    /// Change local sender trust only for a current member, and notify other views.
    pub fn set_team_sender_auto_accept(
        &self,
        team: TeamCircleId,
        user: UserId,
        enabled: bool,
    ) -> Result<usize, EngineError> {
        let circles = self.team_circles.read().expect("team_circles lock");
        if !circles.get(&team).is_some_and(|circle| {
            !circle.is_dissolved() && circle.is_active_device(&self.device_id())
                && circle.policy().expires_at_ms.is_none_or(|exp| exp > now_unix_ms())
                && circle.is_active_user(&user)
        }) {
            return Err(EngineError::State("Team member no longer available".into()));
        }
        let changed = self.storage.set_team_sender_auto_accept(team, user, enabled)?;
        let _ = self.events.send(EngineEvent::TeamCirclesChanged);
        Ok(changed)
    }

    /// Returns all currently awaiting-consent incoming Team dispatch offers.
    pub fn list_pending_team_offers(&self) -> Vec<TeamArrivalOfferSnapshot> {
        let mut offers: Vec<TeamArrivalOfferSnapshot> = self
            .team_runtime
            .pending_incoming_offers
            .lock()
            .expect("pending offers lock")
            .values()
            .map(|p| p.snapshot.clone())
            .collect();
        offers.retain(|offer| self.team_offer_current(offer));
        offers.sort_by_key(|a| std::cmp::Reverse(a.offered_at_ms));
        offers
    }

    /// Returns recent batch dispatch receipt matrices (optionally filtered to `team_circle_id`).
    pub fn list_recent_team_receipts(
        &self,
        team_circle_id: Option<TeamCircleId>,
    ) -> Vec<TeamDispatchBatchReceipt> {
        let mut out: Vec<TeamDispatchBatchReceipt> = self
            .team_runtime
            .batch_receipts
            .lock()
            .expect("batch receipts lock")
            .values()
            .filter(|r| team_circle_id.is_none_or(|tid| r.team_circle_id == tid))
            .cloned()
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.created_at_ms));
        out
    }

    /// Serialize the SQL state check with publishing a prompt or claiming it
    /// for consent. Do not consult current policy when replaying a decision.
    fn register_incoming_offer(
        &self,
        row: &TeamDispatchRow,
        item_rows: &[TeamDispatchItemRow],
        offer: PendingIncomingTeamOffer,
        auto_accept: bool,
        recovery: Option<TeamConsentDecision>,
    ) -> Result<OfferReply, EngineError> {
        let id = row.dispatch_id;
        let circles = self.team_circles.read().expect("team_circles lock");
        if !self.team_peer_active_in(
            &circles,
            row.team_circle_id,
            row.sender_user_id,
            row.sender_device_id,
        ) || (recovery.is_none() && row.expires_at_ms.is_some_and(|exp| exp <= now_unix_ms()))
        {
            return Ok(OfferReply::Reject);
        }
        let mut pending = self
            .team_runtime
            .pending_incoming_offers
            .lock()
            .expect("pending offers lock");
        if self.storage.team_offer_already_cancelled(row.team_circle_id, row.sender_device_id, id)? {
            return Ok(OfferReply::Reject);
        }
        let item_ids: Vec<_> = item_rows.iter().map(|i| i.team_item_id).collect();
        if self.storage.team_item_ids_in_use(id, &item_ids)? {
            return Ok(OfferReply::Reject);
        }
        match self.load_team_dispatch(id)? {
            // A recovery request can never insert an offer or adopt today's trust.
            None if recovery.is_some() => return Ok(OfferReply::Reject),
            None if auto_accept => {
                let collector = IncomingDispatchCollector::from_decision(
                    &offer,
                    &TeamConsentDecision::AcceptAll,
                )
                .ok_or_else(|| EngineError::State("Invalid automatic offer".into()))?;
                self.storage.insert_auto_accepted_offer(row, item_rows)?;
                self.team_runtime
                    .incoming_collectors
                    .lock()
                    .expect("incoming collectors lock")
                    .insert(id, collector);
                return Ok(OfferReply::Replay);
            }
            None => {
                let open: Vec<_> = pending.values()
                    .filter(|o| o.snapshot.sender_device_id == row.sender_device_id).collect();
                if open.len() >= MAX_PENDING_OFFERS_PER_DEVICE
                    || open.iter().map(|o| o.preview_bytes()).sum::<usize>()
                        > MAX_PENDING_OFFER_BYTES_PER_DEVICE
                {
                    // The sender keeps the offer queued and tries again later.
                    return Err(EngineError::State("Too many unanswered Team offers".into()));
                }
                self.storage.insert_team_dispatch_with_items(row, item_rows, None)?
            }
            Some(existing) => {
                if !existing.matches_offer_metadata(row) {
                    return Ok(OfferReply::Reject);
                }
                let stored = self.storage.list_dispatch_items(id)?;
                if !stored.iter().map(|i| &i.summary).eq(offer.items.iter()) {
                    return Ok(OfferReply::Reject);
                }
                if let Some(decision) = recovery {
                    if !valid_team_manifest(&existing, &stored)
                        || self
                            .storage
                            .team_consent(id)?
                            .is_none_or(|(d, _)| d != decision)
                    {
                        return Ok(OfferReply::Reject);
                    }
                    return self.recover_incoming_offer(&existing, &stored, &offer, decision);
                }
                if !existing.matches_pending_offer(row) {
                    let Some((decision, automatic)) = self.storage.team_consent(id)? else {
                        return Ok(OfferReply::Reject);
                    };
                    return Ok(match existing.status {
                        TeamDispatchStatus::AcceptedVerified if automatic => OfferReply::Ack,
                        TeamDispatchStatus::Declined
                            if matches!(decision, TeamConsentDecision::Declined { .. }) =>
                        {
                            OfferReply::Replay
                        }
                        TeamDispatchStatus::Streaming => {
                            let collectors = self
                                .team_runtime
                                .incoming_collectors
                                .lock()
                                .expect("incoming collectors lock");
                            match collectors.get(&id) {
                                Some(c) if !c.finalized && !c.inline_received => OfferReply::Replay,
                                Some(_) => OfferReply::Ack,
                                // Finalization removes the collector before committing
                                // the receipt. Reset this stream and let a retry see the result.
                                None => {
                                    return Err(EngineError::State(
                                        "Team receiver is not ready for replay".into(),
                                    ))
                                }
                            }
                        }
                        _ => OfferReply::Reject,
                    });
                }
            }
        }
        if let std::collections::hash_map::Entry::Vacant(entry) = pending.entry(id) {
            let inserted = entry.insert(offer);
            let _ = self
                .events
                .send(EngineEvent::TeamOfferArrived(inserted.snapshot.clone()));
        }
        Ok(OfferReply::Ack)
    }

    fn recover_incoming_offer(
        &self,
        row: &TeamDispatchRow,
        items: &[TeamDispatchItemRow],
        offer: &PendingIncomingTeamOffer,
        decision: TeamConsentDecision,
    ) -> Result<OfferReply, EngineError> {
        let dispatch_id = row.dispatch_id;
        // Reconciliation has already matched the original peer, manifest
        // and decision. Expiry cannot authorize another inline batch.
        let expired = row.status == TeamDispatchStatus::Expired
            || (row.status == TeamDispatchStatus::Streaming
                && row.expires_at_ms.is_some_and(|limit| limit <= now_unix_ms()));
        if expired {
            if row.status == TeamDispatchStatus::Streaming {
                if !self.transition_team_dispatch(dispatch_id, TeamDispatchStatus::Expired, None)? {
                    return Err(EngineError::State("Team dispatch changed during reconciliation".into()));
                }
                self.team_runtime.incoming_collectors.lock().expect("incoming collectors lock")
                    .remove(&dispatch_id);
            }
            return Ok(OfferReply::Recovery(Box::new(TeamWireMessage::TeamDispatchCancel {
                dispatch_id,
                reason: Some(TEAM_RECOVERY_EXPIRED.into()),
            })));
        }
        let reply = match row.status {
            TeamDispatchStatus::Cancelled => TeamWireMessage::TeamDispatchCancel {
                dispatch_id,
                reason: Some(TEAM_RECOVERY_CANCELLED.into()),
            },
            TeamDispatchStatus::AcceptedVerified => {
                let Some(aggregate_blake3) = row.aggregate_blake3 else {
                    return Ok(OfferReply::Reject);
                };
                let verified_items: Vec<_> = items
                    .iter()
                    .filter_map(|item| Some((item.item_index, item.verified_blake3?)))
                    .collect();
                if !matches_saved_receipt(row, items, &decision, &verified_items, aggregate_blake3)
                {
                    return Ok(OfferReply::Reject);
                }
                TeamWireMessage::TeamDispatchCompleteAck {
                    dispatch_id,
                    verified_items,
                    aggregate_blake3,
                    ok: true,
                    error: None,
                }
            }
            TeamDispatchStatus::Streaming => {
                let Some(expected) = IncomingDispatchCollector::from_decision(offer, &decision)
                else {
                    return Ok(OfferReply::Reject);
                };
                let collectors = self
                    .team_runtime
                    .incoming_collectors
                    .lock()
                    .expect("incoming collectors lock");
                // Finalization removes the collector before committing. Reset
                // and retry instead of racing that commit with another payload.
                let Some(col) = collectors.get(&dispatch_id) else {
                    return Err(EngineError::State("Team receiver is finalizing".into()));
                };
                if col.team_circle_id != row.team_circle_id
                    || col.sender_device_id != row.sender_device_id
                    || col.sender_user_id != row.sender_user_id
                    || col.accepted_indices != expected.accepted_indices
                    || col.summaries != expected.summaries
                {
                    return Ok(OfferReply::Reject);
                }
                if col.finalized
                    || (col.inline_received && col.received_blobs.len() == col.expected_blobs.len())
                {
                    return Err(EngineError::State("Team receiver is finalizing".into()));
                }
                TeamWireMessage::TeamDispatchResponse {
                    dispatch_id,
                    decision,
                    resume_offsets: Vec::new(),
                }
            }
            _ => return Ok(OfferReply::Reject),
        };
        Ok(OfferReply::Recovery(Box::new(reply)))
    }

    /// Responds to a pending incoming Team dispatch offer (`AcceptAll`, `AcceptSubset`, or `Decline`),
    /// optionally saving per-sender `"Auto-accept from <User>"` preference.
    pub async fn respond_team_offer(
        self: &Arc<Self>,
        dispatch_id: DispatchId,
        action: TeamOfferAction,
        accepted_item_ids: Option<Vec<Uuid>>,
        auto_accept_sender: bool,
    ) -> Result<(), EngineError> {
        if self.decide_held_content(dispatch_id, action, accepted_item_ids.as_deref(), auto_accept_sender).await? {
            return Ok(());
        }
        self.decide_incoming_offer(dispatch_id, action, accepted_item_ids, auto_accept_sender)?;
        // A periodic outbox worker can finish the response and the entire
        // transfer before the original user action gets scheduled again.
        if self.storage.team_response_confirmed(dispatch_id)? {
            return Ok(());
        }
        match self.deliver_team_response(dispatch_id).await {
            Err(_) if self.storage.team_response_confirmed(dispatch_id)? => Ok(()),
            result => result,
        }
    }

    /// Answers a delivery that was accepted automatically and then held back,
    /// because its content looks sensitive. Returns `false` for other offers.
    async fn decide_held_content(
        self: &Arc<Self>,
        dispatch_id: DispatchId,
        action: TeamOfferAction,
        accepted_item_ids: Option<&[Uuid]>,
        trust_sender: bool,
    ) -> Result<bool, EngineError> {
        let (accepted, team, sender) = {
            let mut pending = self.team_runtime.pending_incoming_offers.lock().expect("pending offers lock");
            let mut collectors = self.team_runtime.incoming_collectors.lock().expect("incoming collectors lock");
            let Some(col) = collectors.get_mut(&dispatch_id).filter(|c| c.held_for_review) else {
                return Ok(false);
            };
            let left_out: HashSet<u32> = col.payloads.values()
                .filter(|p| match action {
                    TeamOfferAction::AcceptAll => false,
                    TeamOfferAction::Decline => true,
                    TeamOfferAction::AcceptSubset => !accepted_item_ids.unwrap_or_default().contains(&p.team_item_id),
                })
                .map(|p| p.item_index)
                .collect();
            let accepted = left_out.len() < col.payloads.len();
            if accepted {
                col.left_out = left_out;
                col.reviewed = true;
                col.held_for_review = false;
                pending.remove(&dispatch_id);
            }
            (accepted, col.team_circle_id, col.sender_user_id)
        };
        if !accepted {
            self.cancel_team_dispatch_as(dispatch_id, "declined by recipient").await?;
            return Ok(true);
        }
        if !self.finalize_incoming_team_dispatch(dispatch_id).await {
            return Err(EngineError::State("Team offer is no longer pending".into()));
        }
        if trust_sender {
            self.set_team_sender_auto_accept(team, sender, true)?;
        }
        Ok(true)
    }

    fn decide_incoming_offer(
        &self,
        dispatch_id: DispatchId,
        action: TeamOfferAction,
        accepted_item_ids: Option<Vec<Uuid>>,
        trust_sender: bool,
    ) -> Result<(), EngineError> {
        let unavailable = || EngineError::State("Team offer is no longer pending".into());
        // Hold the roster read guard through the SQL commit. Revocation and
        // duplicate registration must both serialize with this decision.
        let circles = self.team_circles.read().expect("team_circles lock");
        let mut pending = self
            .team_runtime
            .pending_incoming_offers
            .lock()
            .expect("pending offers lock");
        let offer = pending.get(&dispatch_id).ok_or_else(unavailable)?;
        let snap = &offer.snapshot;
        if !self.team_peer_active_in(
            &circles,
            snap.team_circle_id,
            snap.sender_user_id,
            snap.sender_device_id,
        ) || snap.expires_at_ms.is_some_and(|exp| exp <= now_unix_ms())
        {
            pending.remove(&dispatch_id);
            return Err(unavailable());
        }
        if !matches!(action, TeamOfferAction::Decline) {
            let wanted = accepted_item_ids.as_ref()
                .filter(|_| matches!(action, TeamOfferAction::AcceptSubset));
            let bytes = total_size(offer.items.iter()
                .filter(|i| wanted.is_none_or(|ids| ids.contains(&i.team_item_id)))
                .map(|i| i.total_size_bytes));
            if !has_room_for(&self.team_runtime.data_dir, bytes) {
                return Err(EngineError::State(
                    "There is not enough free space on this device for these items".into(),
                ));
            }
        }
        let decision = match action {
            TeamOfferAction::Decline => TeamConsentDecision::Declined {
                reason: Some("declined by recipient".into()),
            },
            TeamOfferAction::AcceptAll => TeamConsentDecision::AcceptAll,
            TeamOfferAction::AcceptSubset => {
                let wanted: HashSet<_> =
                    accepted_item_ids.unwrap_or_default().into_iter().collect();
                let accepted_indices: Vec<_> = offer
                    .items
                    .iter()
                    .filter(|i| wanted.contains(&i.team_item_id))
                    .map(|i| i.item_index)
                    .collect();
                if accepted_indices.is_empty() {
                    TeamConsentDecision::Declined {
                        reason: Some("no items selected".into()),
                    }
                } else {
                    TeamConsentDecision::AcceptSubset { accepted_indices }
                }
            }
        };
        let collector = IncomingDispatchCollector::from_decision(offer, &decision);
        if !self
            .storage
            .decide_team_offer(dispatch_id, &decision, trust_sender, now_unix_ms())?
        {
            pending.remove(&dispatch_id);
            return Err(unavailable());
        }
        if let Some(col) = collector {
            self.team_runtime
                .incoming_collectors
                .lock()
                .expect("incoming collectors lock")
                .insert(dispatch_id, col);
            if trust_sender {
                let _ = self.events.send(EngineEvent::TeamCirclesChanged);
            }
        }
        pending.remove(&dispatch_id);
        Ok(())
    }

    /// A successful stream completion acknowledges durable receipt by the sender.
    /// Interrupted responses remain queued across reconnects and process restarts.
    async fn deliver_team_response(self: &Arc<Self>, id: DispatchId) -> Result<(), EngineError> {
        // Both manual and automatic decisions publish their collector under
        // this mutex. A retry cannot join the sending cohort mid-commit.
        {
            let _pending = self.team_runtime.pending_incoming_offers.lock().expect("pending offers lock");
            if self.load_team_dispatch(id)?.is_some_and(|r| r.status == TeamDispatchStatus::Streaming)
                && !self.team_runtime.incoming_collectors.lock().expect("incoming collectors lock").contains_key(&id)
            {
                return Err(EngineError::State("Team response awaits a live collector".into()));
            }
        }
        type Responses = Mutex<HashMap<DispatchId, tokio::sync::watch::Receiver<bool>>>;
        struct Sending<'a>(&'a Responses, DispatchId);
        impl Drop for Sending<'_> {
            fn drop(&mut self) {
                self.0
                    .lock()
                    .expect("sending responses lock")
                    .remove(&self.1);
            }
        }
        let sending = &self.team_runtime.sending_responses;
        let (tx, rx) = tokio::sync::watch::channel(false);
        let existing = {
            let mut active = sending.lock().expect("sending responses lock");
            match active.entry(id) {
                std::collections::hash_map::Entry::Occupied(e) => Some(e.get().clone()),
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(rx);
                    None
                }
            }
        };
        if let Some(mut rx) = existing {
            // A replay and the user action can race the background outbox.
            // Share the actual result, including failure or task cancellation.
            return rx.wait_for(|sent| *sent).await.map(|_| ()).map_err(|_| {
                EngineError::State("Team response saved for retry, delivery unconfirmed".into())
            });
        }
        let _guard = Sending(sending, id);
        let Some((decision, _)) = self.storage.team_consent(id)? else {
            return Err(EngineError::State("Missing Team consent".into()));
        };
        let resp = TeamWireMessage::TeamDispatchResponse {
            dispatch_id: id,
            decision,
            resume_offsets: Vec::new(),
        };
        for _ in 0..2 {
            let Some(row) = self.load_team_dispatch(id)? else {
                break;
            };
            let peer = row.sender_device_id;
            let tid = row.team_circle_id;
            if row.direction != TeamDispatchDirection::Incoming
                || !matches!(
                    row.status,
                    TeamDispatchStatus::Streaming | TeamDispatchStatus::Declined
                )
                || row.expires_at_ms.is_some_and(|exp| exp <= now_unix_ms())
                || !self.team_peer_active(tid, row.sender_user_id, peer)
                || self.connectivity.stopped.load(Ordering::Acquire)
            {
                break;
            }
            let Ok(conn) = self.ensure_team_connected(peer, tid).await else {
                break;
            };
            if !self.team_peer_active(tid, row.sender_user_id, peer)
                || row.expires_at_ms.is_some_and(|exp| exp <= now_unix_ms())
                || self
                    .load_team_dispatch(id)?
                    .is_none_or(|r| r.status != row.status)
            {
                break;
            }
            if row.status == TeamDispatchStatus::Streaming
                && !self.team_runtime.incoming_collectors.lock().expect("incoming collectors lock")
                    .get(&id).is_some_and(|col| col.team_circle_id == tid
                        && col.sender_device_id == peer && !col.finalized)
            {
                break;
            }
            match send_team_message_on_conn(&conn, &resp).await {
                Ok(()) => {
                    self.storage.mark_team_response_delivered(id)?;
                    tx.send_replace(true);
                    return Ok(());
                }
                Err(NetworkError::TeamDispatchClosed) => {
                    self.transition_team_dispatch(id, TeamDispatchStatus::Cancelled, Some("Sender closed offer"))?;
                    self.storage.mark_team_response_delivered(id)?;
                    self.team_runtime.incoming_collectors.lock().expect("incoming collectors lock").remove(&id);
                    return Err(NetworkError::TeamDispatchClosed.into());
                }
                Err(_) => {}
            }
            if conn.close_reason().is_some() {
                self.evict_team_link(peer, tid, conn.stable_id()).await;
            }
        }
        Err(EngineError::State(
            "Team response saved for retry, delivery unconfirmed".into(),
        ))
    }

    // ── Quarantined Team Inbox APIs ─────────────────────────────────────────────────────────────

    /// Lists non-dismissed, unexpired quarantined Team Inbox items grouped into delivery bundles.
    /// NEVER reads from or writes to Personal `paste_items` / `paste_fts`.
    pub fn list_team_inbox(
        &self,
        team_circle_id: Option<TeamCircleId>,
    ) -> Result<Vec<TeamInboxBundle>, EngineError> {
        let now = now_unix_ms();
        let rows = self
            .storage
            .all_team_inbox_items(team_circle_id, now)?;
        let circles: HashMap<TeamCircleId, (String, String)> = self
            .storage
            .list_team_circles(false)?
            .into_iter()
            .map(|c| (c.team_circle_id, (c.name, c.monogram)))
            .collect();

        let mut dispatch_meta: HashMap<DispatchId, (Option<String>, Option<String>)> =
            HashMap::new();
        for row in &rows {
            if let std::collections::hash_map::Entry::Vacant(e) =
                dispatch_meta.entry(row.dispatch_id)
            {
                if let Ok(Some(d)) = self.load_team_dispatch(row.dispatch_id) {
                    e.insert((d.note, d.aggregate_blake3.map(hex::encode)));
                }
            }
        }

        let mut order: Vec<DispatchId> = Vec::new();
        let mut by_dispatch: HashMap<DispatchId, Vec<TeamInboxItemRow>> = HashMap::new();
        for row in rows {
            if !by_dispatch.contains_key(&row.dispatch_id) {
                order.push(row.dispatch_id);
            }
            by_dispatch.entry(row.dispatch_id).or_default().push(row);
        }

        let mut bundles = Vec::with_capacity(order.len());
        for dispatch_id in order {
            let Some(group) = by_dispatch.remove(&dispatch_id) else {
                continue;
            };
            let Some(first) = group.first() else {
                continue;
            };
            let (team_name, team_monogram) = circles
                .get(&first.team_circle_id)
                .cloned()
                .unwrap_or_else(|| ("Team Circle".into(), "TM".into()));
            let (note, blake3_receipt) = dispatch_meta
                .get(&dispatch_id)
                .cloned()
                .unwrap_or((None, None));
            let has_sensitive_items = group.iter().any(|i| i.marked_sensitive);
            let unread = group.iter().any(|i| !i.is_read);
            let sender_user_id = first.sender_user_id;
            let sender_display_name = first.sender_user_name.clone();
            let sender_device_name = first.sender_device_name.clone();
            let received_at_ms = first.received_at_ms;
            let expires_at_ms = first.expires_at_ms;
            let team_circle_id = first.team_circle_id;

            let items = group
                .into_iter()
                .map(|row| TeamInboxItemView {
                    row,
                    team_circle_name: team_name.clone(),
                    team_circle_monogram: team_monogram.clone(),
                    note: note.clone(),
                    blake3_receipt: blake3_receipt.clone(),
                })
                .collect();

            bundles.push(TeamInboxBundle {
                dispatch_id,
                team_circle_id,
                team_circle_name: team_name,
                team_circle_monogram: team_monogram,
                sender_user_id,
                sender_display_name: sender_display_name.clone(),
                sender_initials: compute_initials(&sender_display_name),
                sender_device_name,
                received_at_ms,
                expires_at_ms,
                note,
                items,
                has_sensitive_items,
                unread,
            });
        }

        Ok(bundles)
    }

    /// Explicitly promotes a quarantined Team Inbox item into Personal `paste_items` (idempotent!).
    /// Copies any referenced team-only blobs into the Personal `BlobStore` so promoted clips
    /// survive ephemeral Team Circle expiry.
    pub fn promote_team_item(
        &self,
        team_item_id: Uuid,
        target_space: Option<SpaceId>,
    ) -> Result<Uuid, EngineError> {
        let space = target_space.unwrap_or_else(|| {
            if self.spaces_enabled() {
                SpaceId::Work
            } else {
                SpaceId::Personal
            }
        });

        // Copy any blobs referenced by the Team Inbox item into Personal BlobStore before promotion.
        if let Some(inbox_item) = self.load_team_inbox_item(team_item_id)? {
            let dispatch = self.load_team_dispatch(inbox_item.dispatch_id)?
                .ok_or_else(|| EngineError::State("Team dispatch is unavailable".into()))?;
            if inbox_item.is_dismissed || inbox_item.expires_at_ms.is_some_and(|exp| exp <= now_unix_ms())
                || inbox_item.team_circle_id != dispatch.team_circle_id
                || inbox_item.sender_user_id != dispatch.sender_user_id
                || dispatch.recipient_device_id != self.device_id()
                || !self.team_peer_active(dispatch.team_circle_id, dispatch.sender_user_id, dispatch.sender_device_id)
            {
                return Err(EngineError::State("Team item no longer available".into()));
            }
            // A clip with missing files must not look saved.
            for (_, (hash, size, _)) in expected_blobs_for_payload(0, &inbox_item.payload) {
                self.copy_team_blob_to_personal(&hash, size)?;
            }
        }

        let hlc = self.clock.tick();
        let promoted_id = self
            .storage
            .promote_team_inbox_item_to_personal(team_item_id, self.device_id(), hlc, space)?
            .ok_or_else(|| {
                EngineError::State(format!("Team Inbox item {team_item_id} not found"))
            })?;

        if let Ok(Some(rec)) = self.storage.get_item(promoted_id) {
            let _ = self.events.send(EngineEvent::LocalPasteCaptured(rec));
        }
        let _ = self.events.send(EngineEvent::TeamInboxChanged);
        Ok(promoted_id)
    }

    /// Reads verified blob bytes belonging to a quarantined Team Inbox item (from isolated `team-blobs`).
    pub fn get_team_inbox_blob(&self, blob_hash: &[u8; 32]) -> Result<Option<Vec<u8>>, EngineError> {
        if !self.team_runtime.team_blob_store.has_blob(blob_hash) {
            return Ok(None);
        }
        Ok(Some(self.team_runtime.team_blob_store.get_bytes(blob_hash)?))
    }

    /// Dismisses a quarantined Team Inbox item from the inbox feed and Team FTS index.
    pub fn dismiss_team_inbox_item(&self, team_item_id: Uuid) -> Result<bool, EngineError> {
        let changed = self.storage.dismiss_team_inbox_item(team_item_id)?;
        if changed {
            self.request_team_file_cleanup();
            let _ = self.events.send(EngineEvent::TeamInboxChanged);
        }
        Ok(changed)
    }

    /// Marks a quarantined Team Inbox item as read.
    pub fn mark_team_inbox_read(&self, team_item_id: Uuid) -> Result<bool, EngineError> {
        let changed = self.storage.mark_team_inbox_read(team_item_id)?;
        if changed {
            let _ = self.events.send(EngineEvent::TeamInboxChanged);
        }
        Ok(changed)
    }

    /// Count deliveries without loading their individual clip previews.
    pub fn unread_team_deliveries(&self) -> Result<usize, EngineError> {
        let count: i64 = self.storage.with_conn(|conn| {
            let count = conn.query_row(
                "SELECT COUNT(DISTINCT dispatch_id) FROM team_inbox_items
                 WHERE is_dismissed = 0 AND is_read = 0
                   AND (expires_at_ms IS NULL OR expires_at_ms > ?1)",
                rusqlite::params![now_unix_ms() as i64],
                |r| r.get(0),
            )?;
            Ok(count)
        })?;
        Ok(count.max(0) as usize)
    }

    pub(super) fn count_unread_team_inbox(&self, now_ms: u64) -> Result<usize, EngineError> {
        let count: i64 = self.storage.with_conn(|conn| {
            let c = conn.query_row(
                "SELECT COUNT(*) FROM team_inbox_items
                 WHERE is_dismissed = 0 AND is_read = 0
                   AND (expires_at_ms IS NULL OR expires_at_ms > ?1)",
                rusqlite::params![now_ms as i64],
                |r| r.get(0),
            )?;
            Ok(c)
        })?;
        Ok(count.max(0) as usize)
    }

    fn touch_team_member_last_seen(
        &self,
        team_circle_id: TeamCircleId,
        device_id: DeviceId,
        now_ms: u64,
    ) -> Result<(), EngineError> {
        self.storage.with_conn(|conn| {
            conn.execute(
                "UPDATE team_member_devices SET last_seen_ms = ?3
                 WHERE team_circle_id = ?1 AND device_id = ?2",
                rusqlite::params![team_circle_id.to_hex(), device_id.to_hex(), now_ms as i64],
            )?;
            Ok(())
        })?;
        Ok(())
    }

    fn load_team_dispatch(
        &self,
        dispatch_id: DispatchId,
    ) -> Result<Option<TeamDispatchRow>, EngineError> {
        Ok(self.storage.get_team_dispatch(dispatch_id)?)
    }

    fn load_team_inbox_item(
        &self,
        team_item_id: Uuid,
    ) -> Result<Option<TeamInboxItemRow>, EngineError> {
        Ok(self.storage.get_team_inbox_item(team_item_id)?)
    }

    // ── QUIC /unisync/team/* Connection & Stream Handlers (Personal/Team Firewall) ──────────────

    /// Establishes or reuses a `/unisync/team/1` mTLS connection strictly keyed by `(peer_id, team_circle_id)`.
    pub(super) async fn ensure_team_connected(
        self: &Arc<Self>,
        peer_id: DeviceId,
        team_circle_id: TeamCircleId,
    ) -> Result<quinn::Connection, EngineError> {
        let slot = self.team_runtime.dial_slot(peer_id, team_circle_id);
        let mut failure = slot.lock().await;
        if let Some(existing) = self
            .team_runtime
            .team_links
            .read()
            .await
            .get(&(peer_id, team_circle_id))
            .filter(|l| !l.is_closed())
        {
            return Ok(existing.conn.clone());
        }

        if let Some(msg) = failure.as_ref() {
            return Err(NetworkError::Quic(msg.clone()).into());
        }
        let result = self.dial_team_peer(peer_id, team_circle_id).await;
        // The peer may have dialled us in parallel. Return the agreed winner.
        if let Some(link) = self.team_runtime.team_links.read().await
            .get(&(peer_id, team_circle_id)).filter(|l| !l.is_closed())
        {
            return Ok(link.conn.clone());
        }
        if let Err(err) = &result {
            *failure = Some(err.to_string());
        }
        result
    }

    async fn dial_team_peer(
        self: &Arc<Self>,
        peer_id: DeviceId,
        team_circle_id: TeamCircleId,
    ) -> Result<quinn::Connection, EngineError> {
        let (peer_pub, mut addrs, policy) = {
            let reg = self.team_circles.read().expect("team_circles lock");
            let mgr = reg
                .get(&team_circle_id)
                .ok_or_else(|| EngineError::State("team circle not found".into()))?;
            if mgr.is_dissolved() {
                return Err(EngineError::TeamCircle(TeamCircleError::Dissolved));
            }
            let (_, dev) = mgr
                .find_device(&peer_id)
                .ok_or(NetworkError::UntrustedTeamPeer(peer_id))?;
            let mut candidates: Vec<SocketAddr> = self
                .team_runtime
                .team_peer_addrs
                .lock()
                .expect("team peer addrs lock")
                .get(&(peer_id, team_circle_id))
                .cloned()
                .unwrap_or_default();
            // The admission snapshot can predate both peers' most recent
            // restarts. Try the last authenticated address before that snapshot.
            // It still passes the same route policy and TLS/Team hello checks.
            if let Ok(Some(addr)) = self.storage.team_endpoint(team_circle_id, peer_id, &dev.profile.ed25519_pub) {
                if !candidates.contains(&addr) {
                    candidates.push(addr);
                }
            }
            for ep in &dev.profile.endpoints {
                if let Ok(ip) = ep.ip.parse::<IpAddr>() {
                    let sock = SocketAddr::new(ip, ep.port);
                    if !candidates.contains(&sock) {
                        candidates.push(sock);
                    }
                }
            }
            (dev.profile.ed25519_pub, candidates, mgr.policy().clone())
        };

        let bound = self.local_quic_addr();
        addrs.retain(|addr| {
            addr.port() != 0 && self.dialable(addr)
                && !matches!(addr.ip().to_canonical(), IpAddr::V4(v4) if v4.is_broadcast())
                && is_team_peer_addr_allowed(
                    addr.ip(),
                    bound,
                    policy.lan_only,
                    policy.allow_mesh_vpn,
                )
        });
        if addrs.is_empty() {
            return Err(NetworkError::Quic("no reachable LAN address for team peer".into()).into());
        }

        let mut last_err = None;
        for addr in addrs {
            let started = Instant::now();
            match timeout(
                Duration::from_secs(4),
                self.quic.connect_team_peer(addr, team_circle_id, peer_pub),
            )
            .await
            {
                Ok(Ok(conn)) => {
                    let latency_ms = started.elapsed().as_secs_f64() * 1000.0;
                    if let Err(err) = self
                        .perform_outbound_team_hello(&conn, peer_id, peer_pub, team_circle_id, latency_ms)
                        .await
                    {
                        let refused = matches!(conn.close_reason(),
                            Some(quinn::ConnectionError::ApplicationClosed(close))
                                if close.error_code == QUIC_ERR_UNTRUSTED_TEAM_PEER.into());
                        conn.close(QUIC_ERR_UNTRUSTED_TEAM_PEER.into(), b"hello failed");
                        if refused {
                            self.ask_why_team_refused(addr, peer_id, peer_pub, team_circle_id).await;
                        }
                        last_err = Some(err);
                        continue;
                    }
                    return Ok(conn);
                }
                Ok(Err(e)) => last_err = Some(e.into()),
                Err(_) => last_err = Some(NetworkError::Quic("team connect timed out".into()).into()),
            }
        }
        Err(last_err.unwrap_or_else(|| NetworkError::Quic("team peer unreachable".into()).into()))
    }

    async fn perform_outbound_team_hello(
        self: &Arc<Self>,
        conn: &quinn::Connection,
        peer_id: DeviceId,
        peer_pub: [u8; 32],
        team_circle_id: TeamCircleId,
        latency_ms: f64,
    ) -> Result<(), EngineError> {
        let hello = self.build_team_hello(team_circle_id)?;
        let (mut send, mut recv) = timeout(TEAM_HANDSHAKE_TIMEOUT, conn.open_bi())
            .await
            .map_err(|_| NetworkError::Quic("team hello open_bi timed out".into()))?
            .map_err(|e| NetworkError::Quic(e.to_string()))?;
        write_team_wire_message(&mut send, &hello).await?;
        let _ = send.finish();

        let peer_hello = timeout(TEAM_HANDSHAKE_TIMEOUT, read_team_wire_message(&mut recv))
            .await
            .map_err(|_| NetworkError::Quic("team hello reply timed out".into()))??;
        let Some(TeamWireMessage::TeamHello {
            protocol_version,
            team_circle_id: resp_tid,
            team_epoch,
            head_hash,
            sender_device,
            boot_id,
            ..
        }) = peer_hello
        else {
            return Err(NetworkError::Quic("invalid TeamHello response".into()).into());
        };
        if protocol_version != PROTOCOL_VERSION
            || resp_tid != team_circle_id
            || sender_device.device_id != peer_id
            || sender_device.ed25519_pub != peer_pub
        {
            return Err(NetworkError::UntrustedTeamPeer(peer_id).into());
        }

        self.register_team_link_and_spawn_reader(
            conn.clone(),
            peer_id,
            peer_pub,
            team_circle_id,
            Some(latency_ms),
            team_epoch,
            head_hash,
            boot_id,
        )
        .await;
        Ok(())
    }

    fn build_team_hello(&self, team_circle_id: TeamCircleId) -> Result<TeamWireMessage, EngineError> {
        let reg = self.team_circles.read().expect("team_circles lock");
        let mgr = reg
            .get(&team_circle_id)
            .ok_or_else(|| EngineError::State("team circle not found".into()))?;
        let user_id = self
            .team_runtime
            .user_profile
            .read()
            .expect("user profile lock")
            .user_id;
        Ok(TeamWireMessage::TeamHello {
            protocol_version: PROTOCOL_VERSION,
            team_circle_id,
            team_epoch: mgr.current_epoch(),
            head_hash: mgr.head_hash()?,
            sender_user_id: user_id,
            sender_device: self.local_profile(),
            boot_id: self.boot_id,
        })
    }

    /// Incoming `/unisync/team/1` handler (pre-authorized by `QuicTransport::classify_and_authorize_incoming`
    /// strictly against `TeamCircleRegistry`).
    pub(super) async fn handle_incoming_team_dispatch_conn(
        self: &Arc<Self>,
        conn: quinn::Connection,
        peer_ed25519: [u8; 32],
        peer_id: DeviceId,
        authorized_circles: Vec<TeamCircleId>,
    ) {
        let Ok(Ok((mut send, mut recv))) = timeout(TEAM_HANDSHAKE_TIMEOUT, conn.accept_bi()).await
        else {
            conn.close(QUIC_ERR_UNTRUSTED_TEAM_PEER.into(), b"missing team hello");
            return;
        };

        let Ok(Ok(Some(TeamWireMessage::TeamHello {
            protocol_version,
            team_circle_id,
            team_epoch,
            head_hash,
            sender_device,
            boot_id,
            ..
        }))) = timeout(TEAM_HANDSHAKE_TIMEOUT, read_team_wire_message(&mut recv)).await
        else {
            conn.close(QUIC_ERR_UNTRUSTED_TEAM_PEER.into(), b"invalid team hello");
            return;
        };

        if protocol_version != PROTOCOL_VERSION
            || !authorized_circles.contains(&team_circle_id)
            || sender_device.device_id != peer_id
            || sender_device.ed25519_pub != peer_ed25519
        {
            conn.close(QUIC_ERR_UNTRUSTED_TEAM_PEER.into(), b"unauthorized team circle");
            return;
        }

        // Verify live membership and LAN/MeshVPN policy for this specific team_circle_id.
        let policy_ok = {
            let reg = self.team_circles.read().expect("team_circles lock");
            reg.verify_peer_for_circle(team_circle_id, &peer_ed25519) == Some(peer_id)
                && reg.get(&team_circle_id).is_some_and(|m| {
                    is_team_peer_addr_allowed(
                        conn.remote_address().ip(),
                        self.local_quic_addr(),
                        m.policy().lan_only,
                        m.policy().allow_mesh_vpn,
                    )
                })
        };
        if !policy_ok {
            conn.close(QUIC_ERR_UNTRUSTED_TEAM_PEER.into(), b"team policy rejected");
            return;
        }

        let Ok(reply_hello) = self.build_team_hello(team_circle_id) else {
            conn.close(QUIC_ERR_UNTRUSTED_TEAM_PEER.into(), b"circle unavailable");
            return;
        };
        if write_team_wire_message(&mut send, &reply_hello).await.is_err() {
            return;
        }
        let _ = send.finish();

        self.register_team_link_and_spawn_reader(
            conn,
            peer_id,
            peer_ed25519,
            team_circle_id,
            None,
            team_epoch,
            head_hash,
            boot_id,
        )
        .await;
    }

    fn remember_team_endpoint(&self, team: TeamCircleId, peer: DeviceId, key: &[u8; 32], addr: SocketAddr) {
        let registry = self.team_circles.read().expect("team_circles lock");
        if registry.verify_peer_for_circle(team, key) != Some(peer) {
            return;
        }
        {
            let mut routes = self.team_runtime.team_peer_addrs.lock().expect("team peer addrs lock");
            let addrs = routes.entry((peer, team)).or_default();
            addrs.retain(|old| *old != addr);
            addrs.insert(0, addr);
            addrs.truncate(12);
        }
        if let Err(err) = self.storage.save_team_endpoint(team, peer, key, addr) {
            warn!("Could not save authenticated Team return address: {err}");
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn register_team_link_and_spawn_reader<'a>(
        self: &'a Arc<Self>,
        conn: quinn::Connection,
        peer_id: DeviceId,
        peer_ed25519: [u8; 32],
        team_circle_id: TeamCircleId,
        latency_ms: Option<f64>,
        remote_epoch: u64,
        remote_head_hash: [u8; 32],
        peer_boot_id: Uuid,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
        let remote_addr = conn.remote_address();
        let superseded = Arc::new(tokio::sync::Notify::new());
        let mut roster = self.team_runtime.roster_changed.subscribe();
        let link = ActiveTeamPeerLink {
            conn: conn.clone(),
            peer_id,
            team_circle_id,
            peer_ed25519,
            remote_addr,
            superseded: superseded.clone(),
            latency_ms,
            peer_boot_id,
        };
        let fallback = {
            let mut links = self.team_runtime.team_links.write().await;
            let key = (peer_id, team_circle_id);
            // When both ends dial the same boot, prefer the link initiated
            // by the smaller device ID regardless of registration order.
            let outbound = latency_ms.is_some();
            let keep_existing = links.get(&key).is_some_and(|prev| {
                !prev.is_closed() && prev.peer_boot_id == peer_boot_id
                    && prev.latency_ms.is_some() != outbound
                    && outbound != (self.device_id().0 < peer_id.0)
            });
            if keep_existing {
                // Do not retire a working reverse dial on the strength of a
                // cached QUIC handle alone. Its peer may have gone half-open.
                Some((links[&key].conn.clone(), link))
            } else {
                if let Some(prev) = links.insert(key, link) {
                    if prev.conn.stable_id() != conn.stable_id() {
                        prev.superseded.notify_one();
                    }
                }
                None
            }
        };
        // The authenticated Team hello establishes a dialable return route
        // even when multicast discovery is disabled. Retain a bounded set.
        if fallback.is_none() {
            self.remember_team_endpoint(team_circle_id, peer_id, &peer_ed25519, remote_addr);
        }
        let _ = self.touch_team_member_last_seen(team_circle_id, peer_id, now_unix_ms());
        let _ = self.events.send(EngineEvent::TeamCirclesChanged);

        // Spawn reader loop strictly bound to `(peer_id, team_circle_id)` and `TeamWireMessage` ONLY.
        // Separate control and bulk blob slots so multi-MB Team blob transfers never starve
        // incoming Team offers, responses, cancels, or epoch updates.
        let eng = self.clone();
        let mut stop = self.shutdown_tx.subscribe();
        tokio::spawn(async move {
            let control_slots = Arc::new(tokio::sync::Semaphore::new(128));
            let blob_slots = Arc::new(tokio::sync::Semaphore::new(16));
            // A second dial redirects new work immediately. Keep servicing the old
            // connection until a full idle interval without application data. QUIC
            // keepalives don't count. Drop only the reader's handle so remaining
            // streams can finish without an explicit connection-wide close.
            let drained = async {
                superseded.notified().await;
                let traffic = || {
                    let stats = conn.stats();
                    (stats.frame_tx.stream, stats.frame_rx.stream)
                };
                loop {
                    let before = traffic();
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    if before == traffic() {
                        break;
                    }
                }
            };
            tokio::pin!(drained);
            // A draining reader is no longer in team_links. Recheck on roster
            // changes even if it is blocked waiting for stream capacity.
            let revoked = async {
                loop {
                    if eng.team_circles.read().expect("team_circles lock")
                        .verify_peer_for_circle(team_circle_id, &peer_ed25519) != Some(peer_id)
                    {
                        conn.close(QUIC_ERR_UNTRUSTED_TEAM_PEER.into(), b"revoked");
                        break;
                    }
                    if roster.changed().await.is_err() { break; }
                }
            };
            tokio::pin!(revoked);
            loop {
                let permit = tokio::select! {
                    _ = stop.recv() => break,
                    _ = &mut revoked => break,
                    _ = &mut drained => break,
                    p = control_slots.clone().acquire_owned() => match p {
                        Ok(p) => p,
                        Err(_) => break,
                    },
                };
                tokio::select! {
                    _ = stop.recv() => break,
                    _ = &mut revoked => break,
                    _ = &mut drained => break,
                    bi = conn.accept_bi() => {
                        let Ok((send, recv)) = bi else { break; };
                        // Re-verify Team Circle membership on EVERY incoming stream!
                        let still_member = eng
                            .team_circles
                            .read()
                            .expect("team_circles lock")
                            .verify_peer_for_circle(team_circle_id, &peer_ed25519)
                            == Some(peer_id);
                        if !still_member {
                            conn.close(QUIC_ERR_UNTRUSTED_TEAM_PEER.into(), b"revoked");
                            break;
                        }
                        let eng2 = eng.clone();
                        let blob_slots = blob_slots.clone();
                        let stream_conn = conn.clone();
                        tokio::spawn(async move {
                            eng2.handle_team_bidi_stream(
                                peer_id,
                                team_circle_id,
                                stream_conn,
                                send,
                                recv,
                                permit,
                                blob_slots,
                            )
                            .await;
                        });
                    }
                }
            }
            // Remove this exact connection on close without clobbering a newer replacement link.
            {
                let mut links = eng.team_runtime.team_links.write().await;
                if links
                    .get(&(peer_id, team_circle_id))
                    .is_some_and(|l| l.conn.stable_id() == conn.stable_id())
                {
                    links.remove(&(peer_id, team_circle_id));
                }
            }
            let _ = eng.events.send(EngineEvent::TeamCirclesChanged);
        });

        // Reconcile epochs if behind or diverged, and flush any queued offline dispatches.
        if let Some((preferred, candidate)) = fallback {
            let eng = self.clone();
            tokio::spawn(async move {
                let probe = eng.check_team_connection(&preferred, team_circle_id);
                let healthy = matches!(timeout(Duration::from_secs(3), probe).await, Ok(true));
                let mut links = eng.team_runtime.team_links.write().await;
                let key = (peer_id, team_circle_id);
                if (healthy && preferred.close_reason().is_none())
                    || candidate.is_closed()
                    || links.get(&key).is_some_and(|current|
                        current.conn.stable_id() != preferred.stable_id())
                    || eng.connectivity.stopped.load(Ordering::Acquire)
                    || eng.team_circles.read().expect("team_circles lock")
                        .verify_peer_for_circle(team_circle_id, &peer_ed25519) != Some(peer_id)
                {
                    candidate.superseded.notify_one();
                    return;
                }
                if let Some(previous) = links.insert(key, candidate) {
                    previous.superseded.notify_one();
                }
                drop(links);
                eng.remember_team_endpoint(team_circle_id, peer_id, &peer_ed25519, remote_addr);
                eng.flush_queued_team_dispatches_for(peer_id, team_circle_id).await;
                eng.request_team_epoch_sync(peer_id, team_circle_id).await;
            });
            return;
        }
        let needs_sync = {
            let reg = self.team_circles.read().expect("team_circles lock");
            reg.get(&team_circle_id).is_some_and(|m| {
                m.current_epoch() != remote_epoch
                    || m.head_hash().ok() != Some(remote_head_hash)
                    || !m.is_key_current()
            })
        };
        if needs_sync {
            let eng = self.clone();
            tokio::spawn(async move {
                eng.request_team_epoch_sync(peer_id, team_circle_id).await;
            });
        }
        let eng = self.clone();
        tokio::spawn(async move {
            eng.flush_queued_team_dispatches_for(peer_id, team_circle_id)
                .await;
        });
        })
    }

    async fn flush_queued_team_dispatches_for(
        self: &Arc<Self>,
        peer_id: DeviceId,
        team_circle_id: TeamCircleId,
    ) {
        self.flush_team_closures(Some((peer_id, team_circle_id)));
        let Ok(queued) = self
            .storage
            .queued_dispatches_for_team(peer_id, Some(team_circle_id), now_unix_ms())
        else {
            return;
        };
        for row in queued {
            self.schedule_team_retry(row.dispatch_id, TeamRetryKind::Offer, peer_id);
        }
    }

    /// Periodically retries all unexpired `QueuedOffline` / `Offering` outgoing Team dispatches
    /// using fair `last_attempt_ms` round-robin scheduling so transient link drops recover
    /// automatically without starving offers beyond the 64-row window.
    pub(super) async fn flush_all_queued_team_dispatches(self: &Arc<Self>) {
        if self.connectivity.stopped.load(Ordering::Acquire) {
            return;
        }
        self.retry_pending_team_governance();
        self.publish_renamed_team_device().await;
        // An expired dispatch cannot be selected for network retries. Retry
        // its local journal independently so it can complete with both peers
        // offline. A closed row rejects the insert and releases its slot.
        let waiting: Vec<_> = self.team_runtime.unstaged_receipts.lock().expect("receipt queue")
            .keys().copied().collect();
        for id in waiting {
            let mut entries = self.team_runtime.unstaged_receipts.lock().expect("receipt queue");
            if let Some((digest, at)) = entries.get(&id).and_then(|slot| slot.digest) {
                if self.storage.remember_team_receipt(id, &digest, at).is_ok() {
                    entries.remove(&id);
                }
            }
        }
        self.flush_team_closures(None);
        let now = now_unix_ms();
        {
            let owners = self.team_runtime.inflight_outgoing_dispatches.lock().expect("inflight dispatches lock");
            if let Err(err) = self.storage.recover_idle_team_consents(self.device_id(), now, &owners) {
                warn!("Could not recover pending Team decisions: {err}");
            }
        }
        if let Ok(ids) = self.storage.pending_team_responses(now) {
            let selected: Vec<_> = ids.into_iter()
                .filter_map(|(id, peer)| self.schedule_team_retry(id, TeamRetryKind::Response, peer).then_some(id))
                .collect();
            let _ = self.storage.mark_team_dispatches_attempted(&selected, now);
        }
        let Ok(queued) = self.storage.list_all_queued_offline_dispatches(now) else {
            return;
        };
        if queued.is_empty() {
            return;
        }
        let mut selected_ids = Vec::new();

        let active_circles: HashSet<TeamCircleId> = self
            .team_circles
            .read()
            .expect("team_circles lock")
            .circle_ids()
            .into_iter()
            .collect();
        let inflight_snapshot: HashSet<DispatchId> = self
            .team_runtime
            .inflight_outgoing_dispatches
            .lock()
            .expect("inflight dispatches lock")
            .clone();
        for row in queued {
            if !active_circles.contains(&row.team_circle_id)
                || inflight_snapshot.contains(&row.dispatch_id)
            {
                continue;
            }
            if self.schedule_team_retry(row.dispatch_id, TeamRetryKind::Offer, row.recipient_device_id) {
                selected_ids.push(row.dispatch_id);
            }
        }
        let _ = self.storage.mark_team_dispatches_attempted(&selected_ids, now);
    }

    /// Evicts a cached Team link ONLY when it is already closed at the transport/connection
    /// layer (`l.is_closed()`). NEVER closes or evicts a healthy shared QUIC connection!
    async fn evict_team_link(
        &self,
        peer_id: DeviceId,
        team_circle_id: TeamCircleId,
        stable_id: usize,
    ) {
        let mut links = self.team_runtime.team_links.write().await;
        if links
            .get(&(peer_id, team_circle_id))
            .is_some_and(|l| l.conn.stable_id() == stable_id && l.is_closed())
        {
            links.remove(&(peer_id, team_circle_id));
        }
    }

    async fn broadcast_team_messages(
        self: &Arc<Self>,
        peers: Vec<DeviceId>,
        team_circle_id: TeamCircleId,
        msgs: Vec<TeamWireMessage>,
    ) {
        if peers.is_empty() || msgs.is_empty() {
            return;
        }
        let mut fanout = tokio::task::JoinSet::new();
        for peer_id in peers {
            let eng = self.clone();
            let msgs = msgs.clone();
            fanout.spawn(async move {
                for msg in &msgs {
                    if let Err(err) = eng
                        .send_team_message_to_peer(peer_id, team_circle_id, msg)
                        .await
                    {
                        debug!(
                            peer_id = %peer_id,
                            team_circle_id = %team_circle_id,
                            "stopping ordered team message broadcast after send error: {err}"
                        );
                        break;
                    }
                }
            });
        }
        while fanout.join_next().await.is_some() {}
    }

    async fn send_team_message_to_peer(
        &self,
        peer_id: DeviceId,
        team_circle_id: TeamCircleId,
        msg: &TeamWireMessage,
    ) -> Result<(), NetworkError> {
        let conn = self
            .team_runtime
            .team_links
            .read()
            .await
            .get(&(peer_id, team_circle_id))
            .filter(|l| !l.is_closed())
            .map(|l| l.conn.clone())
            .ok_or_else(|| NetworkError::Quic("no active team link for peer".into()))?;
        match send_team_message_on_conn(&conn, msg).await {
            Ok(()) => Ok(()),
            Err(err) => {
                if conn.close_reason().is_some() {
                    self.evict_team_link(peer_id, team_circle_id, conn.stable_id())
                        .await;
                }
                Err(err)
            }
        }
    }

    async fn request_team_epoch_sync(
        self: &Arc<Self>,
        peer_id: DeviceId,
        team_circle_id: TeamCircleId,
    ) {
        self.request_team_epoch_sync_on(peer_id, team_circle_id, None)
            .await;
    }

    // Require an application reply. Transport keepalives can succeed even
    // after the peer has stopped reading Team streams on this connection.
    async fn check_team_connection(&self, conn: &quinn::Connection, team: TeamCircleId) -> bool {
        let Some(request) = self.team_epoch_request(team) else { return false };
        let Ok((mut send, mut recv)) = conn.open_bi().await else { return false };
        let _ = send.set_priority(crate::transfer::STREAM_PRIORITY_URGENT);
        if write_team_wire_message(&mut send, &request).await.is_err() || send.finish().is_err() {
            return false;
        }
        matches!(read_team_wire_message(&mut recv).await,
            Ok(Some(TeamWireMessage::TeamEpochSyncResponse { team_circle_id, .. }))
            if team_circle_id == team)
    }

    fn team_epoch_request(&self, team_circle_id: TeamCircleId) -> Option<TeamWireMessage> {
        let reg = self.team_circles.read().expect("team_circles lock");
        let mgr = reg.get(&team_circle_id)?;
        Some(TeamWireMessage::TeamEpochSyncRequest {
            team_circle_id,
            head_epoch: mgr.current_epoch(),
            head_hash: mgr.head_hash().ok()?,
            key_epoch_hash: mgr.snapshot().key_epoch_hash,
        })
    }

    async fn request_team_epoch_sync_on(
        self: &Arc<Self>,
        peer_id: DeviceId,
        team_circle_id: TeamCircleId,
        fallback_conn: Option<quinn::Connection>,
    ) {
        let Some(req) = self.team_epoch_request(team_circle_id) else {
            return;
        };
        let cached = self
            .team_runtime
            .team_links
            .read()
            .await
            .get(&(peer_id, team_circle_id))
            .filter(|l| !l.is_closed())
            .map(|l| l.conn.clone());
        let conn = match cached.or_else(|| fallback_conn.filter(|c| c.close_reason().is_none())) {
            Some(c) => c,
            None => match self.ensure_team_connected(peer_id, team_circle_id).await {
                Ok(c) => c,
                Err(_) => return,
            },
        };
        if let Ok(Ok((mut send, mut recv))) = timeout(TEAM_HANDSHAKE_TIMEOUT, conn.open_bi()).await {
            let _ = send.set_priority(crate::transfer::STREAM_PRIORITY_URGENT);
            if write_team_wire_message(&mut send, &req).await.is_ok() {
                let _ = send.finish();
                if let Ok(Ok(Some(TeamWireMessage::TeamEpochSyncResponse {
                    team_circle_id: resp_tid,
                    full_chain,
                    epochs,
                    key_grant,
                }))) = timeout(TEAM_HANDSHAKE_TIMEOUT, read_team_wire_message(&mut recv)).await
                {
                    if resp_tid == team_circle_id {
                        self.apply_remote_team_epochs(
                            team_circle_id,
                            full_chain,
                            epochs,
                            key_grant,
                            peer_id,
                        )
                        .await;
                    }
                }
            }
        }
    }

    // Both the original completion stream and a replay on the offer stream
    // must stage the validated receipt before shutdown can flush the journal.
    // The caller has read the complete frame. No I/O awaits under this guard.
    fn decode_team_control(
        &self,
        payload: &[u8],
        team: TeamCircleId,
        peer: DeviceId,
        recovery: Option<DispatchId>,
    ) -> Result<TeamWireMessage, NetworkError> {
        let _handler = self.team_runtime.receipt_handlers.read().expect("receipt handlers");
        if self.connectivity.stopped.load(Ordering::Acquire) {
            return Err(NetworkError::Quic("Team engine stopped".into()));
        }
        let msg = decode_team_payload(payload)?;
        if let TeamWireMessage::TeamDispatchCompleteAck {
            dispatch_id, verified_items, aggregate_blake3, ok: true, error,
        } = &msg {
            if recovery.is_some_and(|expected| expected != *dispatch_id) || error.is_some() {
                return Err(NetworkError::Quic("Unexpected Team completion".into()));
            }
            #[cfg(test)]
            {
                let mut hook = self.team_runtime.receipt_pause.lock().unwrap();
                if hook.as_ref().is_some_and(|pause| pause.recovery && recovery.is_none()) {
                    // Suppress the independent ACK and wake the real stream
                    // owner as on a lost completion. The receiver stays live.
                    if let Some(state) = self.team_runtime.outgoing_dispatches.lock().unwrap().get_mut(dispatch_id) {
                        state.complete_tx.take();
                    }
                    return Err(NetworkError::Quic("Simulated lost completion".into()));
                }
                if let Some(pause) = hook.take() {
                    let _ = pause.decoded.send(*aggregate_blake3);
                    pause.resume.recv_timeout(Duration::from_secs(15)).unwrap();
                }
            }
            match self.stage_outgoing_receipt(*dispatch_id, team, peer, verified_items, aggregate_blake3) {
                Ok(true) => (),
                Ok(false) if recovery.is_some() => (), // Owner reports invalid saved receipts.
                _ => return Err(NetworkError::Quic("Team receipt was not journaled".into())),
            }
        }
        Ok(msg)
    }

    #[allow(clippy::too_many_arguments)]
    async fn handle_team_bidi_stream(
        self: &Arc<Self>,
        from_peer: DeviceId,
        team_circle_id: TeamCircleId,
        conn: quinn::Connection,
        mut send: quinn::SendStream,
        mut recv: quinn::RecvStream,
        control_permit: tokio::sync::OwnedSemaphorePermit,
        blob_slots: Arc<tokio::sync::Semaphore>,
    ) {
        let engine = self.clone();
        let read = crate::network::read_team_frame_with(&mut recv, move |payload| {
            engine.decode_team_control(payload, team_circle_id, from_peer, None)
        });
        let Ok(Ok(Some(msg))) = timeout(Duration::from_secs(20), read).await else {
            let _ = send.reset(1u32.into());
            return;
        };
        if let TeamWireMessage::TeamDispatchStreamOpen {
            dispatch_id,
            item_index,
            file_index,
            blob_hash,
            start_offset,
            expected_remaining_bytes,
        } = msg
        {
            // Release the control-plane slot immediately so multi-MB Team blob transfers
            // never starve incoming Team offers, responses, cancels, or epoch updates.
            drop(control_permit);
            let Ok(_blob_permit) = blob_slots.acquire_owned().await else {
                return;
            };
            self.handle_incoming_team_blob_stream(
                from_peer,
                team_circle_id,
                dispatch_id,
                item_index,
                file_index,
                blob_hash,
                start_offset,
                expected_remaining_bytes,
                send,
                recv,
            )
            .await;
            return;
        }
        let _ = send.set_priority(crate::transfer::STREAM_PRIORITY_URGENT);
        match msg {
            TeamWireMessage::TeamHeartbeat { .. } => {
                let _ = self.touch_team_member_last_seen(team_circle_id, from_peer, now_unix_ms());
                let _ = send.finish();
            }
            TeamWireMessage::TeamEpochSyncRequest {
                team_circle_id: req_tid,
                head_epoch,
                head_hash,
                ..
            } if req_tid == team_circle_id => {
                let resp = {
                    let reg = self.team_circles.read().expect("team_circles lock");
                    reg.get(&team_circle_id).map(|mgr| {
                        let (full_chain, epochs) = mgr.sync_payload_for(head_epoch, &head_hash);
                        let key_grant = if mgr.is_active_device(&from_peer) {
                            mgr.current_key_grant().ok().flatten()
                        } else {
                            None
                        };
                        TeamWireMessage::TeamEpochSyncResponse {
                            team_circle_id,
                            full_chain,
                            epochs,
                            key_grant,
                        }
                    })
                };
                if let Some(resp) = resp {
                    let _ = write_team_wire_message(&mut send, &resp).await;
                }
                let _ = send.finish();
            }
            TeamWireMessage::TeamEpochUpdate(epoch)
                if epoch.body.team_circle_id == team_circle_id =>
            {
                let index = usize::try_from(epoch.body.epoch).ok();
                let announced_hash = epoch.epoch_hash().ok();
                let outcome = self.apply_remote_team_epochs(team_circle_id, false, vec![epoch], None, from_peer)
                    .await;
                if outcome.persistence_failed {
                    let _ = send.reset(1u32.into());
                    // A failed removal commit stops the ordered broadcast before
                    // the grant. Fetch the matching key on the authenticated link.
                    if self.team_runtime.pending_governance.lock().expect("pending governance lock")
                        .contains_key(&team_circle_id)
                    {
                        self.request_team_epoch_sync_on(from_peer, team_circle_id, Some(conn)).await;
                    }
                    return;
                }
                let _ = send.finish();
                // A peer can have a different signed change at this height,
                // even if its own chain is longer. Request the missing prefix
                // or competing chain and let verified fork choice resolve it.
                let needs_sync = self.team_circles.read().expect("team_circles lock")
                    .get(&team_circle_id).is_some_and(|mgr| {
                        let local_hash = index.and_then(|i| mgr.snapshot().epoch_chain.get(i))
                            .and_then(|stored| stored.epoch_hash().ok());
                        mgr.is_active_device(&from_peer)
                            && (local_hash != announced_hash || !mgr.is_key_current())
                    });
                if needs_sync {
                    self.request_team_epoch_sync_on(from_peer, team_circle_id, Some(conn))
                        .await;
                }
            }
            TeamWireMessage::TeamKeyGrant(grant) if grant.team_circle_id == team_circle_id => {
                let grant_retry = grant.clone();
                let outcome = self
                    .apply_remote_team_epochs(team_circle_id, false, Vec::new(), Some(grant), from_peer)
                    .await;
                if outcome.persistence_failed {
                    let _ = send.reset(1u32.into());
                    return;
                }
                let _ = send.finish();
                // Review #5: If a rotated key grant was rejected/stale due to epoch mismatch
                // or ordering (even if our older local epoch's key was current!), trigger
                // explicit epoch resynchronization and retry installing the grant cleanly.
                let needs_sync = !outcome.self_removed
                    && self
                        .team_circles
                        .read()
                        .expect("team_circles lock")
                        .get(&team_circle_id)
                        .is_some_and(|mgr| {
                            mgr.is_active_device(&from_peer)
                                && (outcome.key_grant_rejected || !mgr.is_key_current())
                        });
                if needs_sync {
                    self.request_team_epoch_sync_on(from_peer, team_circle_id, Some(conn))
                        .await;
                    let needs_retry = self
                        .team_circles
                        .read()
                        .expect("team_circles lock")
                        .get(&team_circle_id)
                        .is_some_and(|mgr| {
                            mgr.is_active_device(&from_peer)
                                && (!mgr.is_key_current()
                                    || (mgr.key_rotation_epoch() == grant_retry.key_epoch
                                        && mgr.snapshot().key_epoch_hash
                                            != grant_retry.rotation_epoch_hash))
                        });
                    if needs_retry {
                        let _ = self
                            .apply_remote_team_epochs(
                                team_circle_id,
                                false,
                                Vec::new(),
                                Some(grant_retry),
                                from_peer,
                            )
                            .await;
                    }
                }
            }
            TeamWireMessage::TeamRevocationNotice {
                team_circle_id: notice_tid,
                epochs_until_revocation,
            } if notice_tid == team_circle_id => {
                let outcome = self.apply_remote_team_epochs(
                    team_circle_id,
                    true,
                    epochs_until_revocation,
                    None,
                    from_peer,
                )
                .await;
                if outcome.persistence_failed {
                    let _ = send.reset(1u32.into());
                    return;
                }
                let _ = send.finish();
            }
            TeamWireMessage::TeamDispatchOffer {
                team_circle_id: offer_tid,
                dispatch_id,
                sender_user_id,
                sender_user_name,
                sender_device_id,
                sender_device_name,
                items,
                // Derived from the items below.
                total_bytes: _,
                note,
                expires_at_ms,
                created_at_ms,
            } if offer_tid == team_circle_id && sender_device_id == from_peer => {
                if items.is_empty()
                    || items.len() > MAX_TEAM_DISPATCH_ITEMS
                    || items.iter().any(|i| i.validate_file_paths().is_err())
                    || items.iter().enumerate().any(|(i, item)| item.item_index as usize != i)
                    || items.iter().map(|i| i.team_item_id).collect::<HashSet<_>>().len() != items.len()
                {
                    let _ = send.finish();
                    return;
                }
                let offered: Vec<u64> = items.iter().map(|i| i.total_size_bytes).collect();
                let total_bytes = total_size(offered.iter().copied());
                let fits = within_limits(&offered);
                // Normal offers end at FIN. Only a copy of the recorded decision
                // on this same authenticated stream requests reconciliation.
                // Bound the trailer to one decision (at most 256 u32 indices)
                // and require FIN. It cannot carry blobs or arbitrary extra frames.
                let Ok(Ok(trailer)) = timeout(TEAM_HANDSHAKE_TIMEOUT, recv.read_to_end(2048)).await
                else {
                    let _ = send.reset(1u32.into());
                    return;
                };
                let recovery = if trailer.is_empty() {
                    None
                } else {
                    let Some((length, payload)) = trailer.split_first_chunk::<4>() else {
                        let _ = send.reset(1u32.into());
                        return;
                    };
                    match decode_team_payload(payload) {
                        Ok(TeamWireMessage::TeamDispatchResponse {
                            dispatch_id: id,
                            decision,
                            resume_offsets,
                        }) if id == dispatch_id
                            && resume_offsets.is_empty()
                            && u32::from_be_bytes(*length) as usize == payload.len() =>
                        {
                            Some(decision)
                        }
                        _ => {
                            let _ = send.reset(1u32.into());
                            return;
                        }
                    }
                };
                let now = now_unix_ms();
                let (team_name, team_monogram, auto_accept_policy, auto_accept_sender) = {
                    let reg = self.team_circles.read().expect("team_circles lock");
                    let Some(mgr) = reg.get(&team_circle_id) else {
                        let _ = send.finish();
                        return;
                    };
                    let circle_row = self
                        .storage
                        .list_team_circles(false)
                        .ok()
                        .and_then(|rows| {
                            rows.into_iter()
                                .find(|r| r.team_circle_id == team_circle_id)
                        });
                    let sender_auto = self
                        .storage
                        .list_team_member_devices(team_circle_id)
                        .ok()
                        .is_some_and(|rows| {
                            rows.iter().any(|r| {
                                r.user_id == sender_user_id && r.auto_accept_sender
                            })
                        });
                    (
                        mgr.policy().name.clone(),
                        mgr.policy().monogram.clone(),
                        circle_row
                            .map(|r| r.auto_accept_policy)
                            .unwrap_or(TeamAutoAcceptPolicy::AskEveryTime),
                        sender_auto,
                    )
                };

                let self_prof = self.user_identity();
                let self_dev = self.local_profile();
                let incoming_row = TeamDispatchRow {
                    dispatch_id,
                    batch_id: None,
                    team_circle_id,
                    direction: TeamDispatchDirection::Incoming,
                    sender_user_id,
                    sender_user_name: sender_user_name.clone(),
                    sender_device_id,
                    sender_device_name: sender_device_name.clone(),
                    recipient_user_id: self_prof.user_id,
                    recipient_user_name: self_prof.display_name,
                    recipient_device_id: self_dev.device_id,
                    recipient_device_name: self_dev.device_name,
                    status: TeamDispatchStatus::AwaitingConsent,
                    note: note.clone(),
                    total_items: items.len() as u32,
                    accepted_items: 0,
                    total_bytes,
                    transferred_bytes: 0,
                    aggregate_blake3: None,
                    error_reason: None,
                    expires_at_ms,
                    created_at_ms,
                    updated_at_ms: now,
                };
                let item_rows: Vec<TeamDispatchItemRow> = items
                    .iter()
                    .map(|s| TeamDispatchItemRow {
                        dispatch_id,
                        item_index: s.item_index,
                        team_item_id: s.team_item_id,
                        source_paste_id: None,
                        primary_type: s.primary_type,
                        title_preview: s.title_preview.clone(),
                        content_hash: s.content_hash,
                        blob_hash: None,
                        total_size_bytes: s.total_size_bytes,
                        sender_overridden_secret: s.marked_sensitive,
                        decision: TeamDispatchItemDecision::Pending,
                        verified_blake3: None,
                        summary: s.clone(),
                    })
                    .collect();

                let has_sensitive_items = items.iter()
                    .any(|i| i.marked_sensitive || crate::team_shield::offer_looks_sensitive(i));
                // Security invariant: NEVER auto-accept items flagged sensitive!
                let should_auto_accept = !has_sensitive_items
                    && (auto_accept_sender
                        || auto_accept_policy == TeamAutoAcceptPolicy::AutoAcceptAll
                        || (auto_accept_policy == TeamAutoAcceptPolicy::AutoAcceptUnder10Mb
                            && total_bytes <= TEAM_AUTO_ACCEPT_UNDER_10MB_BYTES))
                    && has_room_for(&self.team_runtime.data_dir, total_bytes);

                let snapshot =
                    build_arrival_offer_snapshot(&incoming_row, team_name, team_monogram, &items);
                let is_recovery = recovery.is_some();
                let action = match if fits { self.register_incoming_offer(
                    &incoming_row,
                    &item_rows,
                    PendingIncomingTeamOffer { snapshot, items },
                    should_auto_accept,
                    recovery,
                ) } else { Ok(OfferReply::Reject) } {
                    Ok(action) => action,
                    Err(err) => {
                        warn!(%dispatch_id, "could not register Team offer: {err}");
                        let _ = send.reset(1u32.into());
                        return;
                    }
                };
                if let OfferReply::Recovery(reply) = action {
                    if write_team_wire_message(&mut send, &reply).await.is_ok() {
                        let _ = send.finish();
                    }
                    return;
                }
                let reply = if matches!(action, OfferReply::Reject) {
                    TeamWireMessage::TeamDispatchCancel {
                        dispatch_id,
                        reason: is_recovery.then(|| TEAM_RECOVERY_REJECTED.into()),
                    }
                } else {
                    TeamWireMessage::TeamDispatchOfferAck {
                        dispatch_id,
                        received_at_ms: now,
                    }
                };
                // Even if the ACK is lost, a committed auto decision can be
                // delivered independently and a retry will see the exact choice.
                let respond = matches!(action, OfferReply::Replay);
                if write_team_wire_message(&mut send, &reply).await.is_ok() && send.finish().is_ok()
                {
                    let _ = timeout(Duration::from_secs(2), send.stopped()).await;
                }
                if respond {
                    self.schedule_team_retry(dispatch_id, TeamRetryKind::Response, from_peer);
                }
            }
            TeamWireMessage::TeamDispatchResponse {
                dispatch_id,
                decision,
                ..
            } => {
                // Record before FIN, including the window before the spawned
                // continuation gets polled. Duplicate deliveries are idempotent.
                match self.storage.record_peer_consent(
                    dispatch_id,
                    team_circle_id,
                    from_peer,
                    &decision,
                    now_unix_ms(),
                ) {
                    Ok(PeerConsentOutcome::Recorded) => {}
                    Ok(PeerConsentOutcome::Closed) => {
                        let _ = send.reset(TEAM_DISPATCH_CLOSED.into());
                        return;
                    }
                    Ok(PeerConsentOutcome::Duplicate) => {
                        let _ = send.finish();
                        return;
                    }
                    Ok(PeerConsentOutcome::Rejected) => {
                        let _ = send.reset(1u32.into());
                        return;
                    }
                    Err(err) => {
                        warn!(%dispatch_id, "could not record Team consent: {err}");
                        let _ = send.reset(1u32.into());
                        return;
                    }
                }
                // PRO-124 Item 5: Deliver to an active waiter, buffer for an in-flight runner,
                // or resume a recovered/queued dispatch so `TeamDispatchResponse` is never
                // dropped on a closed `consent_tx` or concurrent teardown.
                let mut current_decision = Some(decision);
                while let Some(dec) = current_decision.take() {
                    enum ResponseAction {
                        Send(oneshot::Sender<TeamConsentDecision>, TeamConsentDecision),
                        Buffered,
                        Resume(TeamConsentDecision),
                        Ignore,
                    }
                    let action = {
                        let mut out = self
                            .team_runtime
                            .outgoing_dispatches
                            .lock()
                            .expect("outgoing dispatches lock");
                        let inflight = self
                            .team_runtime
                            .inflight_outgoing_dispatches
                            .lock()
                            .expect("inflight dispatches lock");
                        if let Some(st) = out.get_mut(&dispatch_id).filter(|st| {
                            st.team_circle_id == team_circle_id
                                && st.recipient_device_id == from_peer
                        }) {
                            if st.consent_tx.as_ref().is_some_and(|tx| tx.is_closed()) {
                                st.consent_tx = None;
                            }
                            if let Some(tx) = st.consent_tx.take() {
                                ResponseAction::Send(tx, dec)
                            } else if inflight.contains(&dispatch_id) {
                                st.pending_decision = Some(dec);
                                ResponseAction::Buffered
                            } else {
                                ResponseAction::Resume(dec)
                            }
                        } else if self.load_team_dispatch(dispatch_id).ok().flatten().is_some_and(
                            |row| {
                                row.direction == TeamDispatchDirection::Outgoing
                                    && row.team_circle_id == team_circle_id
                                    && row.recipient_device_id == from_peer
                                    && matches!(
                                        row.status,
                                        TeamDispatchStatus::Offering
                                            | TeamDispatchStatus::QueuedOffline
                                            | TeamDispatchStatus::AwaitingConsent
                                    )
                            },
                        ) {
                            ResponseAction::Resume(dec)
                        } else {
                            ResponseAction::Ignore
                        }
                    };
                    match action {
                        ResponseAction::Send(tx, dec) => {
                            if let Err(unsent) = tx.send(dec) {
                                current_decision = Some(unsent);
                            }
                        }
                        ResponseAction::Buffered | ResponseAction::Ignore => {}
                        ResponseAction::Resume(dec) => {
                            let eng = self.clone();
                            tokio::spawn(async move {
                                eng.resume_outgoing_dispatch_after_response(
                                    dispatch_id,
                                    from_peer,
                                    team_circle_id,
                                    dec,
                                )
                                .await;
                            });
                        }
                    }
                }
                let _ = send.finish();
            }
            TeamWireMessage::TeamDispatchInlineBatch {
                dispatch_id,
                payloads,
            } => {
                let ready_to_finalize = {
                    let mut collectors = self
                        .team_runtime
                        .incoming_collectors
                        .lock()
                        .expect("incoming collectors lock");
                    let Some(col) = collectors.get_mut(&dispatch_id) else {
                        let _ = send.reset(1u32.into());
                        return;
                    };
                    if col.team_circle_id != team_circle_id || col.sender_device_id != from_peer {
                        let _ = send.reset(1u32.into());
                        return;
                    }
                    let rejection = if col.expires_at_ms.is_some_and(|deadline| deadline <= now_unix_ms()) {
                        Some((TeamDispatchStatus::Expired, None, TEAM_DISPATCH_EXPIRED))
                    } else if !col.receive_inline(payloads) {
                        Some((TeamDispatchStatus::Failed, Some("Team manifest changed"), TEAM_DISPATCH_CLOSED))
                    } else {
                        None
                    };
                    if let Some((status, reason, reset)) = rejection {
                        // Leave the collector retryable on a storage fault.
                        if self.transition_team_dispatch(dispatch_id, status, reason).is_err() {
                            let _ = send.reset(1u32.into());
                            return;
                        }
                        collectors.remove(&dispatch_id);
                        #[cfg(test)]
                        if reset == TEAM_DISPATCH_EXPIRED && self.team_runtime.lose_expiry_reset.swap(false, Ordering::AcqRel) {
                            // Simulate losing the reason before it reaches the sender.
                            let _ = send.reset(1u32.into());
                            return;
                        }
                        let _ = send.reset(reset.into());
                        return;
                    }
                    col.expected_blobs.len() == col.received_blobs.len()
                };
                let _ = send.finish();
                if ready_to_finalize {
                    self.finalize_incoming_team_dispatch(dispatch_id).await;
                }
            }
            TeamWireMessage::TeamDispatchCompleteAck {
                dispatch_id,
                verified_items,
                aggregate_blake3,
                ok,
                error,
            } => {
                // Successful acknowledgements have already been journaled.
                let tx = {
                    let mut out = self
                        .team_runtime
                        .outgoing_dispatches
                        .lock()
                        .expect("outgoing dispatches lock");
                    out.get_mut(&dispatch_id)
                        .filter(|st| {
                            st.team_circle_id == team_circle_id
                                && st.recipient_device_id == from_peer
                        })
                        .and_then(|st| st.complete_tx.take())
                };
                if let Some(tx) = tx {
                    let _ = tx.send(TeamCompleteAckResult {
                        verified_items,
                        aggregate_blake3,
                        ok,
                        error,
                    });
                }
                let _ = send.finish();
            }
            TeamWireMessage::TeamDispatchCancel {
                dispatch_id,
                reason,
            } => {
                // Serialize a close arriving on an independent QUIC stream
                // with offer registration, including a not-yet-inserted row.
                let mut pending = self.team_runtime.pending_incoming_offers.lock().expect("pending offers lock");
                let Ok(row) = self.load_team_dispatch(dispatch_id) else {
                    let _ = send.reset(1u32.into());
                    return;
                };
                if row.is_none() {
                    if self.storage.remember_early_team_cancel(team_circle_id, from_peer, dispatch_id).is_ok() {
                        let _ = send.finish();
                    } else {
                        let _ = send.reset(1u32.into());
                    }
                    return;
                }
                if !row.is_some_and(|row| row.team_circle_id == team_circle_id
                    && match row.direction {
                        TeamDispatchDirection::Incoming => row.sender_device_id == from_peer,
                        TeamDispatchDirection::Outgoing => row.recipient_device_id == from_peer,
                    })
                {
                    let _ = send.finish();
                    return;
                }
                match self.transition_team_dispatch(dispatch_id, TeamDispatchStatus::Cancelled, reason.as_deref()) {
                    Ok(true) => (),
                    Ok(false) => {
                        let _ = send.finish();
                        return;
                    }
                    Err(_) => {
                        let _ = send.reset(1u32.into());
                        return;
                    }
                }
                let removed = pending.remove(&dispatch_id).is_some();
                drop(pending);
                if removed {
                    let _ = self.events.send(EngineEvent::TeamCirclesChanged);
                }
                if let Some(st) = self
                    .team_runtime
                    .outgoing_dispatches
                    .lock()
                    .expect("outgoing dispatches lock")
                    .remove(&dispatch_id)
                {
                    st.cancel_flag.store(true, Ordering::Release);
                    st.cancel_notify.notify_waiters();
                }
                self.team_runtime
                    .incoming_collectors
                    .lock()
                    .expect("incoming collectors lock")
                    .remove(&dispatch_id);
                self.request_team_file_cleanup();
                let _ = send.finish();
            }
            _ => {
                let _ = send.finish();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn handle_incoming_team_blob_stream(
        self: &Arc<Self>,
        from_peer: DeviceId,
        team_circle_id: TeamCircleId,
        dispatch_id: DispatchId,
        item_index: u32,
        file_index: u32,
        blob_hash: [u8; 32],
        start_offset: u64,
        expected_remaining_bytes: u64,
        mut send: quinn::SendStream,
        mut recv: quinn::RecvStream,
    ) {
        if start_offset != 0 {
            let _ = send.reset(1u32.into());
            return;
        }
        let expected = {
            let collectors = self
                .team_runtime
                .incoming_collectors
                .lock()
                .expect("incoming collectors lock");
            collectors
                .get(&dispatch_id)
                .filter(|c| {
                    c.team_circle_id == team_circle_id
                        && c.sender_device_id == from_peer
                        && c.inline_received && !c.finalized
                        && c.expires_at_ms.is_none_or(|deadline| deadline > now_unix_ms())
                        && c.accepted_indices.contains(&item_index)
                })
                .and_then(|c| c.expected_blobs.get(&(item_index, file_index)))
                .is_some_and(|(exp_hash, exp_size, _)| {
                    *exp_hash == blob_hash && *exp_size == expected_remaining_bytes
                })
        };
        let space = reserve_space(
            free_space(&self.team_runtime.data_dir), &self.team_runtime.incoming_bytes, expected_remaining_bytes,
        );
        if !expected || space.is_none() {
            let _ = send.reset(1u32.into());
            return;
        }

        const TEAM_BLOB_READ_TIMEOUT: Duration = Duration::from_secs(30);
        // Persist strictly into the isolated Team BlobStore (NEVER Personal `self.blob_store`!),
        // sealed chunk by chunk as it arrives.
        let team_blobs = self.team_runtime.team_blob_store.clone();
        let Ok(Ok(mut writer)) = tokio::task::spawn_blocking(move || {
            team_blobs.sealed_writer(blob_hash, expected_remaining_bytes)
        }).await else {
            let _ = send.reset(1u32.into());
            return;
        };
        let mut total_read = 0u64;
        loop {
            let mut len_buf = [0u8; 4];
            if !matches!(
                timeout(TEAM_BLOB_READ_TIMEOUT, recv.read_exact(&mut len_buf)).await,
                Ok(Ok(()))
            ) {
                let _ = send.reset(1u32.into());
                return;
            }
            let chunk_len = u32::from_be_bytes(len_buf) as usize;
            if chunk_len == 0 {
                break;
            }
            if chunk_len > STREAM_CHUNK_SIZE * 4
                || total_read.saturating_add(chunk_len as u64) > expected_remaining_bytes
            {
                let _ = send.reset(1u32.into());
                return;
            }
            let mut chunk = vec![0u8; chunk_len];
            if !matches!(
                timeout(TEAM_BLOB_READ_TIMEOUT, recv.read_exact(&mut chunk)).await,
                Ok(Ok(()))
            ) {
                let _ = send.reset(1u32.into());
                return;
            }
            writer = match tokio::task::spawn_blocking(move || writer.push(&chunk).map(|()| writer)).await {
                Ok(Ok(writer)) => writer,
                failed => {
                    if let Ok(Err(err)) = failed {
                        warn!(%dispatch_id, "Could not store an incoming Team file: {err}");
                    }
                    let _ = send.reset(1u32.into());
                    return;
                }
            };
            total_read = total_read.saturating_add(chunk_len as u64);
        }

        let complete_msg = match timeout(TEAM_BLOB_READ_TIMEOUT, read_team_wire_message(&mut recv)).await {
            Ok(Ok(Some(TeamWireMessage::TeamDispatchStreamComplete {
                dispatch_id: cid,
                item_index: cidx,
                file_index: cfidx,
                blake3_hash,
                ..
            }))) if cid == dispatch_id && cidx == item_index && cfidx == file_index => blake3_hash,
            _ => {
                let _ = send.reset(1u32.into());
                return;
            }
        };

        if total_read != expected_remaining_bytes || complete_msg != blob_hash {
            let _ = send.reset(1u32.into());
            return;
        }
        let files_in_use = self.team_runtime.files_in_use.read().await;
        // Verifies the digest before the file appears under its hash.
        if !matches!(tokio::task::spawn_blocking(move || writer.finish()).await, Ok(Ok(()))) {
            let _ = send.reset(1u32.into());
            return;
        }

        let ready_to_finalize = {
            let mut collectors = self
                .team_runtime
                .incoming_collectors
                .lock()
                .expect("incoming collectors lock");
            if let Some(col) = collectors.get_mut(&dispatch_id).filter(|col| {
                col.team_circle_id == team_circle_id && col.sender_device_id == from_peer
                    && col.inline_received && !col.finalized
                    && col.expected_blobs.get(&(item_index, file_index))
                        .is_some_and(|(hash, size, _)| *hash == blob_hash && *size == total_read)
            }) {
                col.received_blobs.insert((item_index, file_index));
                !col.finalized
                    && col.inline_received
                    && col.expected_blobs.len() == col.received_blobs.len()
            } else {
                let _ = send.reset(1u32.into());
                self.request_team_file_cleanup();
                return;
            }
        };
        drop(files_in_use);
        let _ = send.finish();

        if ready_to_finalize {
            self.finalize_incoming_team_dispatch(dispatch_id).await;
        }
    }

    // A signed departure and inbox publication must have a single order even
    // if saving the new roster fails. The callback is synchronous.
    fn with_active_team_sender<T>(
        &self, team: TeamCircleId, user: UserId, device: DeviceId, expires: Option<u64>,
        commit: impl FnOnce(u64) -> T,
    ) -> Option<T> {
        let reg = self.team_circles.read().expect("team_circles lock");
        let now = now_unix_ms();
        if !self.team_peer_active_in(&reg, team, user, device)
            || expires.is_some_and(|deadline| deadline <= now)
        {
            return None;
        }
        Some(commit(now))
    }

    /// Publishes a complete delivery. Returns whether it reached the inbox.
    async fn finalize_incoming_team_dispatch(self: &Arc<Self>, dispatch_id: DispatchId) -> bool {
        // The files have no inbox item until the commit below.
        let files_in_use = self.team_runtime.files_in_use.read().await;
        let col_opt = {
            let mut collectors = self
                .team_runtime
                .incoming_collectors
                .lock()
                .expect("incoming collectors lock");
            if let Some(c) = collectors.get_mut(&dispatch_id) {
                if c.finalized || c.held_for_review {
                    return false;
                }
                c.finalized = true;
            }
            collectors.remove(&dispatch_id)
        };
        let Some(col) = col_opt else {
            return false;
        };

        let now = now_unix_ms();
        if col.payloads.len() != col.accepted_indices.len()
            || col.expires_at_ms.is_some_and(|exp| exp <= now)
            || !self.team_peer_active(col.team_circle_id, col.sender_user_id, col.sender_device_id)
        {
            self.request_team_file_cleanup();
            return false;
        }
        // Do not rely on the sender to name the content or to point out that
        // it is sensitive. Look at everything that arrived.
        let (col, sensitive) = match self.check_incoming_content(col).await {
            CheckedDelivery::Complete(col, sensitive) => (*col, sensitive),
            CheckedDelivery::Refused(reason) => {
                self.refuse_incoming(dispatch_id, reason).await;
                return false;
            }
            CheckedDelivery::Stopped => return false,
        };
        if !sensitive.is_empty() && !col.reviewed
            && !matches!(self.storage.team_consent(dispatch_id), Ok(Some((_, false))))
        {
            self.hold_for_review(dispatch_id, col, &sensitive);
            return false;
        }
        let mut inbox_items = Vec::with_capacity(col.payloads.len());
        let mut verified_items = Vec::new();
        let mut total_bytes = 0u64;

        let mut sorted_indices: Vec<u32> = col.payloads.keys().copied().collect();
        sorted_indices.sort();

        for idx in sorted_indices {
            let Some(payload) = col.payloads.get(&idx) else {
                continue;
            };
            let summary = col.summaries.get(&idx);
            let title_preview = summary
                .map(|s| s.title_preview.clone())
                .unwrap_or_else(|| format!("{:?} item", payload.primary_type));
            let marked_sensitive = summary.is_some_and(|s| s.marked_sensitive) || sensitive.contains(&idx);

            let inbox_row = TeamInboxItemRow {
                team_item_id: payload.team_item_id,
                dispatch_id,
                team_circle_id: col.team_circle_id,
                sender_user_id: col.sender_user_id,
                sender_user_name: col.sender_user_name.clone(),
                sender_device_name: col.sender_device_name.clone(),
                primary_type: payload.primary_type,
                title_preview,
                content_hash: payload.content_hash,
                total_size_bytes: payload.total_size_bytes,
                marked_sensitive,
                is_read: false,
                is_dismissed: col.left_out.contains(&idx),
                promoted_paste_id: None,
                saved_file_dir: None,
                expires_at_ms: col.expires_at_ms,
                received_at_ms: now,
                payload: payload.clone(),
            };
            inbox_items.push(inbox_row);
            verified_items.push((idx, payload.content_hash));
            total_bytes = total_bytes.saturating_add(payload.total_size_bytes);
        }

        let aggregate_blake3 = compute_aggregate_blake3(&verified_items);
        let Some(committed) = self.with_active_team_sender(
            col.team_circle_id, col.sender_user_id, col.sender_device_id, col.expires_at_ms,
            |commit_time| self.storage.complete_team_dispatch_verified(
                dispatch_id, &verified_items, total_bytes, &aggregate_blake3, commit_time,
                Some((&col.team_name, &inbox_items)),
            ),
        ) else { return false };
        drop(files_in_use);
        match committed {
            Ok(true) => (),
            Ok(false) => {
                self.request_team_file_cleanup();
                return false;
            }
            Err(_) => {
                self.refuse_incoming(dispatch_id, "Could not save Team items").await;
                return false;
            }
        }
        if !col.left_out.is_empty() {
            self.request_team_file_cleanup();
        }
        let ack = TeamWireMessage::TeamDispatchCompleteAck {
            dispatch_id,
            verified_items,
            aggregate_blake3,
            ok: true,
            error: None,
        };
        if let Ok(conn) = self
            .ensure_team_connected(col.sender_device_id, col.team_circle_id)
            .await
        {
            if send_team_message_on_conn(&conn, &ack).await.is_err() {
                let _ = self
                    .send_team_message_to_peer(col.sender_device_id, col.team_circle_id, &ack)
                    .await;
            }
        } else {
            let _ = self
                .send_team_message_to_peer(col.sender_device_id, col.team_circle_id, &ack)
                .await;
        }
        let _ = self.events.send(EngineEvent::TeamInboxChanged);
        true
    }

    fn retry_pending_team_governance(&self) {
        let reg = self.team_circles.read().expect("team_circles lock");
        let mut pending = self.team_runtime.pending_governance.lock().expect("pending governance lock");
        pending.retain(|&tid, wipe| {
            match (reg.get(&tid), *wipe) {
                (Some(mgr), None) => {
                    let role = mgr.role_of_device(&self.device_id()).unwrap_or(TeamRole::Member);
                    self.storage.save_team_circle_snapshot(mgr.snapshot(), role).is_err()
                }
                (None, Some(status)) => self.storage.wipe_team_circle_credentials(
                    tid, status, now_unix_ms(),
                ).is_err(),
                // A later local leave or fresh admission superseded the pending change.
                _ => false,
            }
        });
    }

    async fn apply_remote_team_epochs(
        self: &Arc<Self>,
        team_circle_id: TeamCircleId,
        full_chain: bool,
        epochs: Vec<TeamEpoch>,
        key_grant: Option<TeamKeyGrant>,
        from_peer: DeviceId,
    ) -> ApplyTeamEpochsOutcome {
        let now = now_unix_ms();
        let mut follow_up = Vec::new();
        let (changed, self_removed_status, key_grant_rejected, persistence_failed) = {
            let mut reg = self.team_circles.write().expect("team_circles lock");
            let Some(mgr) = reg.get_mut(&team_circle_id) else {
                return ApplyTeamEpochsOutcome::default();
            };
            let mut next = mgr.clone();
            let mut any_change = false;
            let mut grant_rejected = false;
            if !epochs.is_empty() {
                if full_chain {
                    if let Ok(merge) = next.reconcile_chain(epochs) {
                        any_change |= merge.changed_local();
                    }
                } else {
                    for ep in epochs {
                        if next.apply_remote_epoch(ep).is_ok() {
                            any_change = true;
                        }
                    }
                }
            }
            // Any member can pass the key on to somebody who does not have it yet.
            // Only somebody who may rotate it can replace the one in use.
            let may_replace = matches!(
                next.role_of_device(&from_peer),
                Some(TeamRole::Host | TeamRole::CoHost)
            );
            if let Some(grant) = key_grant.filter(|grant| {
                may_replace || !next.is_key_current()
                    || grant.rotation_epoch_hash != next.snapshot().key_epoch_hash
            }) {
                if next.apply_key_grant(grant).is_ok() {
                    any_change = true;
                } else {
                    grant_rejected = true;
                }
            }
            if any_change && next.key_rotation_due(&self.device_id()) {
                match next.rotate_key(&self.identity, "a member left", now) {
                    Ok((epoch, grant)) => {
                        follow_up.push(TeamWireMessage::TeamEpochUpdate(epoch));
                        follow_up.push(TeamWireMessage::TeamKeyGrant(grant));
                    }
                    Err(err) => warn!(%team_circle_id, "Could not replace the Team key: {err}"),
                }
            }
            any_change |= !follow_up.is_empty();

            let self_id = self.device_id();
            let removed_status = if next.is_dissolved() {
                Some(TeamCircleStatus::Dissolved)
            } else if !next.is_active_device(&self_id) {
                // A competing revocation may also displace the entire branch
                // that admitted us. No explicit revocation of our ID is needed.
                Some(TeamCircleStatus::Revoked)
            } else {
                None
            };

            let mut persistence_failed = false;
            let mut pending = self.team_runtime.pending_governance.lock().expect("pending governance lock");
            let removed: Vec<_> = mgr.active_devices().into_iter()
                .map(|dev| dev.profile.device_id)
                .filter(|id| !next.is_active_device(id))
                .collect();
            if removed.iter().any(|id| {
                next.requires_host_approval(mgr.find_device(id).map(|(u, _)| &u.profile.user_id), id)
            }) {
                self.withdraw_team_join_credential(team_circle_id);
            }
            if removed_status.is_some() || !removed.is_empty() || pending.contains_key(&team_circle_id) {
                if let Err(err) = self.storage.stage_team_removal(next.snapshot(), removed_status) {
                    // Still attempt the primary write and enforce the removal in memory.
                    tracing::error!(%team_circle_id, "Could not journal Team removal: {err}");
                }
            }
            if let Some(status) = removed_status {
                if status == TeamCircleStatus::Dissolved {
                    // Any former member can tell the ones that were offline.
                    if let Err(err) = self.storage
                        .save_team_farewell(team_circle_id, &next.snapshot().epoch_chain, now)
                    {
                        warn!(%team_circle_id, "Could not keep the Team farewell: {err}");
                    }
                }
                reg.remove(&team_circle_id);
                if let Err(err) = self.storage.wipe_team_circle_credentials(team_circle_id, status, now) {
                    tracing::error!(%team_circle_id, "Team credential wipe failed: {err}");
                    persistence_failed = true;
                    pending.insert(team_circle_id, Some(status));
                } else {
                    pending.remove(&team_circle_id);
                }
            } else if any_change || pending.contains_key(&team_circle_id) {
                let role = next.role_of_device(&self_id).unwrap_or(TeamRole::Member);
                if let Err(err) = self.storage.save_team_circle_snapshot(next.snapshot(), role) {
                    tracing::error!(%team_circle_id, "Team snapshot save failed: {err}");
                    if removed.is_empty() && !pending.contains_key(&team_circle_id) {
                        return ApplyTeamEpochsOutcome {
                            persistence_failed: true,
                            ..Default::default()
                        };
                    }
                    // Enforce the verified removal immediately, even on a failed
                    // disk. Reset the control stream until the roster is durable.
                    persistence_failed = true;
                    pending.insert(team_circle_id, None);
                    for id in removed {
                        let _ = self.storage.purge_outbox_for_device(team_circle_id, id, now);
                    }
                } else {
                    pending.remove(&team_circle_id);
                }
                *mgr = next;
            }
            (
                any_change || removed_status.is_some(),
                removed_status,
                grant_rejected,
                persistence_failed,
            )
        };

        self.arm_team_join_credentials();
        if self_removed_status.is_some() {
            self.finish_pending_separation();
            self.discard_team_dispatches(team_circle_id);
            self.request_team_file_cleanup();
            let mut links = self.team_runtime.team_links.write().await;
            links.retain(|(_, tid), link| {
                if *tid == team_circle_id {
                    link.conn
                        .close(QUIC_ERR_UNTRUSTED_TEAM_PEER.into(), b"revoked");
                    false
                } else {
                    true
                }
            });
        } else if changed {
            self.prune_revoked_team_dispatches(team_circle_id);
            self.team_runtime.roster_changed.send_replace(());
            // Sever any live team_links whose peers were revoked by the adopted epoch.
            let reg_snap = self
                .team_circles
                .read()
                .expect("team_circles lock")
                .get(&team_circle_id)
                .cloned();
            if let Some(mgr) = reg_snap {
                let mut links = self.team_runtime.team_links.write().await;
                links.retain(|(pid, tid), link| {
                    if *tid == team_circle_id && !mgr.is_active_device(pid) {
                        link.conn
                            .close(QUIC_ERR_UNTRUSTED_TEAM_PEER.into(), b"revoked");
                        false
                    } else {
                        true
                    }
                });
            }
        }

        if changed {
            self.refresh_team_mdns_advertisement();
            let _ = self.events.send(EngineEvent::TeamCirclesChanged);
        }
        if !follow_up.is_empty() && self_removed_status.is_none() && !persistence_failed {
            let peers = self.team_circles.read().expect("team_circles lock")
                .get(&team_circle_id).map(|mgr| self.other_team_devices(mgr)).unwrap_or_default();
            let engine = self.clone();
            self.runtime.spawn(async move {
                engine.broadcast_team_messages(peers, team_circle_id, follow_up).await;
            });
        }
        ApplyTeamEpochsOutcome {
            key_grant_rejected,
            persistence_failed,
            self_removed: self_removed_status.is_some(),
        }
    }

    /// The invitation keeps working. Only the short code is replaced.
    fn replace_exhausted_room_code(&self, team: TeamCircleId, used: Option<&ActiveTeamJoinCredential>) {
        let mut codes = self.team_runtime.active_room_codes.lock().expect("room codes lock");
        let Some(live) = codes.get_mut(&team) else { return };
        if used.is_some_and(|c| c.room_code == live.room_code) {
            live.room_code = generate_team_room_code();
            drop(codes);
            let _ = self.events.send(EngineEvent::TeamCirclesChanged);
        }
    }

    /// The signed history that explains why `peer` can no longer reach a team
    /// here: it was removed, or this device left or dissolved the team. It holds
    /// no key, and only devices that were on the roster receive it.
    fn team_farewell_for(
        &self, team: TeamCircleId, peer: DeviceId, conn: &quinn::Connection,
    ) -> Option<TeamWireMessage> {
        let now = now_unix_ms();
        let limit_key = format!("farewell:{peer}");
        {
            let mut limiter = self.team_runtime.join_rate_limiter.lock().expect("team join rate limiter lock");
            limiter.check_allowed(&limit_key, now).ok()?;
            limiter.record_failure(&limit_key, now);
        }
        let live = {
            let reg = self.team_circles.read().expect("team_circles lock");
            reg.get(&team).map(|mgr| {
                let user = mgr.snapshot().epoch_chain.iter().rev()
                    .flat_map(|ep| &ep.body.users)
                    .find(|u| u.devices.iter().any(|d| d.profile.device_id == peer))
                    .map(|u| u.profile.user_id);
                mgr.revocation_notice_for_device(peer)
                    .or_else(|| mgr.revocation_notice_for_user(user?))
            })
        };
        let epochs = match live {
            Some(notice) => notice?,
            None => self.storage.team_farewell(team, now).ok()??,
        };
        let policy = &epochs.last()?.body.policy;
        if !is_team_peer_addr_allowed(conn.remote_address().ip(),
            self.local_quic_addr(), policy.lan_only, policy.allow_mesh_vpn)
            || !epochs.iter().any(|ep| ep.body.users.iter()
                .any(|u| u.devices.iter().any(|d| d.profile.device_id == peer)))
        {
            return None;
        }
        Some(TeamWireMessage::TeamRevocationNotice {
            team_circle_id: team,
            epochs_until_revocation: epochs,
        })
    }

    /// A member refused our Team connection. Ask it for the signed reason over
    /// the join channel, which accepts former members. Earlier releases do not
    /// answer, and nothing changes then.
    async fn ask_why_team_refused(
        self: &Arc<Self>, addr: SocketAddr, peer: DeviceId, peer_pub: [u8; 32], team: TeamCircleId,
    ) {
        let Some(request) = self.team_epoch_request(team) else { return };
        let exchange = async {
            let conn = self.quic.connect_team_join(addr).await.ok()?;
            if crate::network::QuicTransport::peer_identity_from_connection(&conn)
                != Some((peer_pub, peer))
            {
                return None;
            }
            let (mut send, mut recv) = conn.open_bi().await.ok()?;
            write_team_wire_message(&mut send, &request).await.ok()?;
            send.finish().ok()?;
            read_team_wire_message(&mut recv).await.ok()?
        };
        if let Ok(Some(TeamWireMessage::TeamRevocationNotice { team_circle_id, epochs_until_revocation })) =
            timeout(TEAM_HANDSHAKE_TIMEOUT, exchange).await
        {
            if team_circle_id == team {
                self.apply_remote_team_epochs(team, true, epochs_until_revocation, None, peer).await;
            }
        }
    }

    /// Incoming `/unisync/team/join/1` SPAKE2 Host acceptor handler.
    pub(super) async fn handle_incoming_team_join_quic(
        self: &Arc<Self>,
        conn: quinn::Connection,
        peer_ed25519: [u8; 32],
        peer_id: DeviceId,
    ) {
        let Ok(Ok((mut send, mut recv))) = timeout(TEAM_HANDSHAKE_TIMEOUT, conn.accept_bi()).await
        else {
            return;
        };
        let Ok(Ok(Some(intent))) = timeout(TEAM_HANDSHAKE_TIMEOUT, read_team_wire_message(&mut recv)).await
        else {
            return;
        };
        if let TeamWireMessage::TeamEpochSyncRequest { team_circle_id, .. } = &intent {
            if let Some(notice) = self.team_farewell_for(*team_circle_id, peer_id, &conn) {
                let _ = write_team_wire_message(&mut send, &notice).await;
            }
            let _ = send.finish();
            let _ = timeout(Duration::from_secs(2), send.stopped()).await;
            return;
        }
        let TeamWireMessage::TeamJoinIntent {
            team_circle_id,
            mode,
            session_id,
            joiner_device_id,
            ..
        } = &intent
        else {
            return;
        };
        let team_circle_id = *team_circle_id;
        let mode = *mode;
        let session_id = *session_id;
        let peer_key = conn.remote_address().ip().to_string();
        let now = now_unix_ms();

        let code_key = team_circle_id.to_hex();
        let step1: Result<(TeamJoinHostSession, TeamWireMessage, ActiveTeamJoinCredential), String> = (|| {
            if *joiner_device_id != peer_id {
                return Err("Could not verify this device".into());
            }
            let circle = {
                let reg = self.team_circles.read().expect("team_circles lock");
                reg.get(&team_circle_id)
                    .cloned()
                    .ok_or_else(|| "Team Circle not found".to_string())?
            };
            if !is_team_peer_addr_allowed(
                conn.remote_address().ip(),
                self.local_quic_addr(),
                circle.policy().lan_only,
                circle.policy().allow_mesh_vpn,
            ) {
                return Err("Team Circle join is restricted to local LAN".into());
            }
            let cred = {
                let codes = self
                    .team_runtime
                    .active_room_codes
                    .lock()
                    .expect("room codes lock");
                codes
                    .get(&team_circle_id)
                    .cloned()
                    .ok_or_else(|| "No active Team join credential".to_string())?
            };
            if now > cred.expires_at_ms {
                return Err("Team join code has expired".into());
            }
            let secret_bytes: Vec<u8> = match mode {
                TeamJoinMode::RoomCode6 => cred.room_code.as_bytes().to_vec(),
                TeamJoinMode::QrSecret => cred.qr_secret.to_vec(),
            };
            let mut limiter = self
                .team_runtime
                .join_rate_limiter
                .lock()
                .expect("team join rate limiter lock");
            let mut team_limiter = self.team_runtime.room_code_limiter.lock()
                .expect("room code limiter lock");
            if mode == TeamJoinMode::RoomCode6 && team_limiter.check_allowed(&code_key, now).is_err() {
                return Err("Too many wrong codes were entered for this team. \
                    Use the invitation link or try again in a few minutes".into());
            }
            let pair = TeamJoinHostSession::handle_intent(
                &circle,
                self.identity.clone(),
                mode,
                &secret_bytes,
                &intent,
                &mut limiter,
                &peer_key,
                now,
            )
            .map_err(|e| e.to_string())?;
            // Consume 1 rate-limit attempt immediately upon issuing a SPAKE2 TeamJoinOffer so an
            // attacker cannot bypass the 3-attempt sliding window by dropping before TeamJoinProof
            // or firing parallel attempts. A valid TeamJoinProof clears the bucket via record_success.
            limiter.record_failure(&peer_key, now);
            if mode == TeamJoinMode::RoomCode6 {
                team_limiter.record_failure(&code_key, now);
            }
            Ok((pair.0, pair.1, cred))
        })();
        // The offer that uses up the last attempt also retires the code. This
        // attempt may still succeed, because it is checked against the code it used.
        if mode == TeamJoinMode::RoomCode6
            && self.team_runtime.room_code_limiter.lock().expect("room code limiter lock")
                .check_allowed(&code_key, now).is_err()
        {
            self.replace_exhausted_room_code(team_circle_id, step1.as_ref().ok().map(|s| &s.2));
        }

        let (mut host_sess, offer, used) = match step1 {
            Ok(pair) => pair,
            Err(reason) => {
                let _ = write_team_wire_message(
                    &mut send,
                    &TeamWireMessage::TeamJoinCancel { session_id, reason },
                )
                .await;
                let _ = send.finish();
                let _ = timeout(Duration::from_secs(2), send.stopped()).await;
                return;
            }
        };

        if write_team_wire_message(&mut send, &offer).await.is_err() {
            return;
        }
        let Ok(Ok(Some(proof))) =
            timeout(TEAM_HANDSHAKE_TIMEOUT, read_team_wire_message(&mut recv)).await
        else {
            return;
        };

        let step2: Result<(TeamWireMessage, TeamEpoch, Vec<DeviceId>), String> = (|| {
            let personal = self.circle.read().expect("circle lock");
            let personal_peer = personal.as_ref().is_some_and(|c| c.is_active_member(&peer_id));
            let mut reg = self.team_circles.write().expect("team_circles lock");
            let mgr = reg
                .get_mut(&team_circle_id)
                .ok_or_else(|| "Team Circle no longer active".to_string())?;
            // A removal or rotation since the first message ends this attempt.
            // The registry lock orders this check against both.
            if !self.team_runtime.active_room_codes.lock().expect("room codes lock")
                .get(&team_circle_id).is_some_and(|live| live.qr_secret == used.qr_secret)
            {
                return Err("This Team join code is no longer valid".into());
            }
            let mut next = mgr.clone();
            let mut scratch_limiter = TeamJoinRateLimiter::new();
            let (commit, new_epoch) = host_sess
                .handle_proof(&proof, &mut next, &mut scratch_limiter, &peer_key, now_unix_ms())
                .map_err(|e| e.to_string())?;
            let Some((user, entry)) = next.find_device(&peer_id) else {
                return Err("Joining device not found".into());
            };
            if entry.profile.ed25519_pub != peer_ed25519
                || (user.role != TeamRole::Member && (!personal_peer
                    || user.profile.user_id != self.user_identity().user_id
                    || !next.policy().allow_self_device_addition))
            {
                return Err("A separate Teams identity is required".into());
            }
            self.team_runtime
                .join_rate_limiter
                .lock()
                .expect("team join rate limiter lock")
                .record_success(&peer_key);
            if mode == TeamJoinMode::RoomCode6 {
                self.team_runtime.room_code_limiter.lock().expect("room code limiter lock")
                    .forgive_latest(&code_key);
            }
            let local_role = next
                .role_of_device(&self.device_id())
                .unwrap_or(TeamRole::Host);
            self.storage
                .save_team_circle_snapshot(next.snapshot(), local_role)
                .map_err(|e| e.to_string())?;
            let other_peers: Vec<DeviceId> = next
                .active_devices()
                .into_iter()
                .map(|d| d.profile.device_id)
                .filter(|&d| d != self.device_id())
                .collect();
            *mgr = next;
            Ok((commit, new_epoch, other_peers))
        })();

        match step2 {
            Ok((commit, new_epoch, other_peers)) => {
                let written = write_team_wire_message(&mut send, &commit).await.is_ok();
                let _ = send.finish();
                let _ = timeout(Duration::from_secs(2), send.stopped()).await;
                let linked = self.team_runtime.team_links.read().await
                    .get(&(peer_id, team_circle_id)).is_some_and(|link| !link.is_closed());
                if !written && !linked {
                    // The joiner never received the snapshot. Withdraw the
                    // admission instead of listing a device that is not here.
                    if let Err(err) = self.revoke_team_access(team_circle_id, new_epoch.body.author_user_id,
                        Some(peer_id), None, Some(&new_epoch)).await
                    {
                        warn!("Could not withdraw an unfinished Team admission: {err}");
                    }
                    return;
                }
                let ep_msg = TeamWireMessage::TeamEpochUpdate(new_epoch);
                self.broadcast_team_messages(other_peers, team_circle_id, vec![ep_msg])
                    .await;
                self.refresh_team_mdns_advertisement();
                let _ = self.events.send(EngineEvent::TeamCirclesChanged);
            }
            Err(reason) => {
                let _ = write_team_wire_message(
                    &mut send,
                    &TeamWireMessage::TeamJoinCancel { session_id, reason },
                )
                .await;
                let _ = send.finish();
                let _ = timeout(Duration::from_secs(2), send.stopped()).await;
            }
        }
    }

    /// Incoming `/unisync/team/nearby/1` LAN-only Host Approval handler.
    pub(super) async fn handle_incoming_team_nearby_join_quic(
        self: &Arc<Self>,
        conn: quinn::Connection,
        peer_ed25519: [u8; 32],
        peer_id: DeviceId,
    ) {
        let Ok(Ok((mut send, mut recv))) = timeout(TEAM_HANDSHAKE_TIMEOUT, conn.accept_bi()).await
        else {
            return;
        };
        let Ok(Ok(Some(req))) = timeout(TEAM_HANDSHAKE_TIMEOUT, read_team_wire_message(&mut recv)).await
        else {
            return;
        };
        let TeamWireMessage::TeamNearbyJoinRequest {
            team_circle_id,
            ..
        } = &req
        else {
            let _ = write_team_wire_message(
                &mut send,
                &TeamWireMessage::TeamNearbyRejected("invalid nearby join request".into()),
            )
            .await;
            let _ = send.finish();
            return;
        };
        let team_circle_id = *team_circle_id;

        let validated: Result<(TeamUserProfile, TeamDeviceEntry, String, String), String> = (|| {
            if !is_team_peer_addr_allowed(
                conn.remote_address().ip(),
                self.local_quic_addr(),
                true, // Nearby join is ALWAYS strictly LAN-only
                false,
            ) {
                return Err("Nearby Team join is strictly LAN-only".into());
            }
            if team_circle_id == HOST_CHOOSES {
                let TeamWireMessage::TeamNearbyJoinRequest { user_profile, device, .. } = &req else {
                    return Err("Invalid request".into());
                };
                if device.profile.device_id != peer_id || device.profile.ed25519_pub != peer_ed25519
                    || !unisync_protocol::is_valid_wire_device_name(&device.profile.device_name)
                    || validate_team_name(&user_profile.display_name).is_err()
                    || crate::team_circle::verify_user_device_binding(user_profile, &device.profile, &device.binding).is_err()
                {
                    return Err("Could not verify this device".into());
                }
                return Ok((user_profile.clone(), device.clone(), String::new(), String::new()));
            }
            let reg = self.team_circles.read().expect("team_circles lock");
            let mgr = reg.get(&team_circle_id).ok_or_else(|| "Team Circle not found".to_string())?;
            let Some((host_user, _)) = mgr.find_device(&self.device_id()) else {
                return Err("Not a member of this Team Circle".into());
            };
            if !matches!(host_user.role, TeamRole::Host | TeamRole::CoHost) {
                return Err("Only Host or CoHost may approve nearby Team joins".into());
            }
            let (user_prof, dev_entry) =
                validate_nearby_join_request(mgr, &req).map_err(|e| e.to_string())?;
            if dev_entry.profile.device_id != peer_id
                || dev_entry.profile.ed25519_pub != peer_ed25519
            {
                return Err("Nearby joiner certificate mismatch".into());
            }
            Ok((
                user_prof,
                dev_entry,
                mgr.policy().name.clone(),
                host_user.profile.display_name.clone(),
            ))
        })();

        let (joiner_user, joiner_dev, team_name, host_user_name) = match validated {
            Ok(v) => v,
            Err(reason) => {
                let _ = write_team_wire_message(
                    &mut send,
                    &TeamWireMessage::TeamNearbyRejected(reason),
                )
                .await;
                let _ = send.finish();
                return;
            }
        };

        if self.separate_legacy_team_profile().is_err() {
            let _ = write_team_wire_message(&mut send, &TeamWireMessage::TeamNearbyRejected(
                "Could not prepare the Teams profile. Try again.".into(),
            )).await;
            let _ = send.finish();
            return;
        }
        if joiner_user.user_id == self.user_identity().user_id
            && !self.active_members().iter().any(|dev| dev.device_id == peer_id)
        {
            let _ = write_team_wire_message(&mut send, &TeamWireMessage::TeamNearbyRejected(
                "Separate this device from your other Teams before joining.".into(),
            )).await;
            let _ = send.finish();
            return;
        }

        let Ok(ekm) = QuicTransport::export_team_nearby_ekm(&conn, team_circle_id) else {
            let _ = write_team_wire_message(
                &mut send,
                &TeamWireMessage::TeamNearbyRejected("TLS verification export failed".into()),
            )
            .await;
            let _ = send.finish();
            return;
        };

        let motif = derive_visual_verification_motif(&ekm);
        let request_id = Uuid::now_v7();
        let (approve_tx, approve_rx) = oneshot::channel();
        let prompt = TeamNearbyJoinPrompt {
            request_id,
            peer_device_id: peer_id,
            team_circle_id,
            user_id: joiner_user.user_id,
            display_name: joiner_user.display_name.clone(),
            device_name: joiner_dev.profile.device_name.clone(),
            platform: joiner_dev.profile.platform,
            verification_code: motif.sas_display.clone(),
            motif_seed: hex::encode(ekm),
            motif,
            requested_at_ms: now_unix_ms(),
            incoming: true,
        };

        let keys = [format!("nearby:{peer_id}"), format!("nearby-ip:{}", conn.remote_address().ip())];
        let reserved = {
            let mut pending = self.team_runtime.pending_nearby_joins.lock().expect("pending nearby joins lock");
            let mut limiter = self.team_runtime.join_rate_limiter.lock().expect("team join rate limiter lock");
            let now = now_unix_ms();
            if pending.values().filter(|p| p.prompt.incoming).count() >= 32
                || pending.values().any(|p| p.prompt.incoming && p.prompt.peer_device_id == peer_id)
                || keys.iter().any(|key| limiter.check_allowed(key, now).is_err())
            {
                false
            } else {
                for key in &keys { limiter.record_failure(key, now); }
                pending.insert(request_id, PendingTeamNearbyJoin { prompt, response: Some(approve_tx) });
                true
            }
        };
        if !reserved {
            let _ = write_team_wire_message(&mut send, &TeamWireMessage::TeamNearbyRejected(
                "A request is already pending or too many attempts were made. Try again later.".into(),
            )).await;
            let _ = send.finish();
            let _ = timeout(Duration::from_secs(2), send.stopped()).await;
            return;
        }
        if write_team_wire_message(&mut send, &TeamWireMessage::TeamNearbyWaiting {
            team_circle_id, team_name, host_user_name, host_device: self.local_profile(),
        }).await.is_err() {
            self.team_runtime.pending_nearby_joins.lock().expect("pending nearby joins lock")
                .remove(&request_id);
            let _ = self.events.send(EngineEvent::TeamNearbyJoinChanged);
            return;
        }
        let _ = self.events.send(EngineEvent::TeamNearbyJoinChanged);
        let _ = self.events.send(EngineEvent::TeamCirclesChanged);

        let approved = tokio::select! {
            biased;
            _ = conn.closed() => None,
            res = timeout(TEAM_NEARBY_APPROVAL_WINDOW, approve_rx) => {
                res.ok().and_then(Result::ok).flatten()
            }
        };

        self.team_runtime
            .pending_nearby_joins
            .lock()
            .expect("pending nearby joins lock")
            .remove(&request_id);
        let _ = self.events.send(EngineEvent::TeamNearbyJoinChanged);

        let Some(approval) = approved else {
            let _ = write_team_wire_message(
                &mut send,
                &TeamWireMessage::TeamNearbyRejected("Join request was declined by host".into()),
            )
            .await;
            let _ = send.finish();
            let _ = self.events.send(EngineEvent::TeamCirclesChanged);
            return;
        };

        let (team_circle_id, draft, confirmed) = match approval {
            NearbyApproval::Existing(id, tx) => (id, None, tx),
            NearbyApproval::Create(circle, tx) => (circle.team_circle_id(), Some(circle), tx),
        };
        let joining_user_id = joiner_user.user_id;
        let admitted: Result<(TeamCircleSnapshot, TeamEpoch, Vec<DeviceId>), String> = (|| {
            let personal = self.circle.read().expect("circle lock");
            let personal_peer = personal.as_ref().is_some_and(|c| c.is_active_member(&peer_id));
            let mut reg = self.team_circles.write().expect("team_circles lock");
            let mgr = draft.as_deref().or_else(|| reg.get(&team_circle_id))
                .ok_or_else(|| "Team Circle no longer active".to_string())?;
            if conn.close_reason().is_some() || mgr.find_device(&peer_id).is_some()
                || (draft.is_some() && (reg.get(&team_circle_id).is_some()
                    || mgr.role_of_user(&self.user_identity().user_id) != Some(TeamRole::Host)))
                || !self.can_approve_team_join(mgr, now_unix_ms()) {
                return Err("Team approval is no longer available".into());
            }
            // A privileged companion must be a current personal device of the
            // approving user, even when a different approver knows its user ID.
            if mgr.role_of_user(&joiner_user.user_id).is_some_and(|role| role != TeamRole::Member)
                && (!personal_peer || joining_user_id != self.user_identity().user_id
                    || !mgr.policy().allow_self_device_addition)
            {
                return Err("Approve this device from your own Teams profile".into());
            }
            let verified = TeamWireMessage::TeamNearbyJoinRequest {
                team_circle_id,
                user_profile: joiner_user.clone(),
                device: joiner_dev.clone(),
            };
            validate_nearby_join_request(mgr, &verified).map_err(|e| e.to_string())?;
            let mut next = mgr.clone();
            let assigned_role = next
                .role_of_user(&joiner_user.user_id)
                .unwrap_or(TeamRole::Member);
            let new_epoch = next
                .add_device(
                    &self.identity,
                    joiner_user,
                    assigned_role,
                    joiner_dev,
                    now_unix_ms(),
                )
                .map_err(|e| e.to_string())?;
            let local_role = next
                .role_of_device(&self.device_id())
                .unwrap_or(TeamRole::Host);
            self.storage
                .save_team_circle_snapshot(next.snapshot(), local_role)
                .map_err(|e| e.to_string())?;
            let snap = next.snapshot().clone();
            let others: Vec<DeviceId> = next
                .active_devices()
                .into_iter()
                .map(|d| d.profile.device_id)
                .filter(|&d| d != self.device_id() && d != peer_id)
                .collect();
            reg.insert(next);
            Ok((snap, new_epoch, others))
        })();

        match admitted {
            Ok((snap, new_epoch, others)) => {
                let acknowledged = write_team_wire_message(
                    &mut send,
                    &TeamWireMessage::TeamNearbyApproved(Box::new(snap)),
                ).await.is_ok() && matches!(
                    timeout(TEAM_HANDSHAKE_TIMEOUT, read_team_wire_message(&mut recv)).await,
                    Ok(Ok(Some(TeamWireMessage::TeamNearbyJoined)))
                );
                let _ = send.finish();
                // Once a snapshot may have left this device, rolling it back is
                // unsafe. Revoke an unconfirmed admission and rotate access instead.
                if !acknowledged {
                    let linked = self.team_runtime.team_links.read().await
                        .get(&(peer_id, team_circle_id)).is_some_and(|link| !link.is_closed());
                    if !linked {
                        // The first admission is the entire new circle. Do not
                        // leave a usable empty one or destroy later membership changes.
                        if draft.is_some() && self.discard_unconfirmed_circle(&new_epoch) {
                            self.finish_pending_separation();
                            self.refresh_team_mdns_advertisement();
                            let _ = self.events.send(EngineEvent::TeamCirclesChanged);
                            return;
                        }
                        if self.revoke_team_access(team_circle_id, joining_user_id, Some(peer_id),
                            None, Some(&new_epoch)).await.is_err() {
                            warn!("Could not revoke an unconfirmed Team admission");
                        }
                        return;
                    }
                }
                {
                    let reg = self.team_circles.read().expect("team_circles lock");
                    if !reg.get(&team_circle_id).is_some_and(|mgr|
                        mgr.is_current_admission(peer_id, &new_epoch))
                    {
                        return;
                    }
                    let _ = confirmed.send(team_circle_id);
                }
                {
                    let mut limiter = self.team_runtime.join_rate_limiter.lock().expect("team join rate limiter lock");
                    for key in &keys { limiter.record_success(key); }
                }
                let ep_msg = TeamWireMessage::TeamEpochUpdate(new_epoch);
                self.broadcast_team_messages(others, team_circle_id, vec![ep_msg])
                    .await;
                self.refresh_team_mdns_advertisement();
                let _ = self.events.send(EngineEvent::TeamCirclesChanged);
            }
            Err(reason) => {
                let _ = write_team_wire_message(
                    &mut send,
                    &TeamWireMessage::TeamNearbyRejected(reason),
                )
                .await;
                let _ = send.finish();
            }
        }
    }

    fn discard_unconfirmed_circle(&self, admission: &TeamEpoch) -> bool {
        let tid = admission.body.team_circle_id;
        {
            let mut reg = self.team_circles.write().expect("team_circles lock");
            if !reg.get(&tid).is_some_and(|mgr| mgr.snapshot().latest_epoch == *admission)
                || self.storage.wipe_team_circle_credentials(
                    tid, TeamCircleStatus::Dissolved, now_unix_ms(),
                ).is_err()
            {
                return false;
            }
            reg.remove(&tid);
        }
        self.team_runtime.active_room_codes.lock().expect("room codes lock").remove(&tid);
        self.discard_team_dispatches(tid);
        true
    }
}

#[derive(Debug)]
enum TeamOfferAttemptError {
    /// Transport/connection-level closure (`open_bi` `ConnectionError`, `WriteError::ConnectionLost`,
    /// `ReadError::ConnectionLost`, or `conn.close_reason().is_some()`).
    ConnectionLost(String),
    /// Per-stream failure on a healthy connection (timeout, stream reset, `Stopped`,
    /// `FinishedEarly`, malformed frame). MUST NOT close or evict the shared QUIC connection!
    StreamFailed(String),
}

async fn send_team_offer_attempt(
    conn: &quinn::Connection,
    offer: &TeamWireMessage,
) -> Result<TeamWireMessage, TeamOfferAttemptError> {
    send_team_offer_frames(conn, offer, None).await
}

// Recovery appends the sender's copy of the original response to the offer.
// A plain OfferAck (including one from an older peer) never authorizes a resend.
async fn send_team_offer_frames(
    conn: &quinn::Connection,
    offer: &TeamWireMessage,
    recovery: Option<(&UniSyncEngine, DeviceId, &TeamConsentDecision)>,
) -> Result<TeamWireMessage, TeamOfferAttemptError> {
    let framed = {
        let heavy = matches!(
            offer,
            TeamWireMessage::TeamDispatchOffer { items, .. }
                if items
                    .iter()
                    .filter_map(|i| i.thumbnail_bytes.as_ref().map(Vec::len))
                    .sum::<usize>()
                    >= crate::network::CBOR_BLOCKING_OFFLOAD_BYTES
        );
        if heavy {
            let owned = offer.clone();
            tokio::task::spawn_blocking(move || encode_team_frame(&owned))
                .await
                .map_err(|e| TeamOfferAttemptError::StreamFailed(e.to_string()))?
                .map_err(|e| TeamOfferAttemptError::StreamFailed(e.to_string()))?
        } else {
            encode_team_frame(offer)
                .map_err(|e| TeamOfferAttemptError::StreamFailed(e.to_string()))?
        }
    };

    let fut = async {
        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| TeamOfferAttemptError::ConnectionLost(e.to_string()))?;
        let _ = send.set_priority(crate::transfer::STREAM_PRIORITY_URGENT);
        send.write_all(&framed).await.map_err(|e| match e {
            quinn::WriteError::ConnectionLost(ce) => {
                TeamOfferAttemptError::ConnectionLost(ce.to_string())
            }
            other if conn.close_reason().is_some() => {
                TeamOfferAttemptError::ConnectionLost(other.to_string())
            }
            other => TeamOfferAttemptError::StreamFailed(other.to_string()),
        })?;
        if let (Some((_, _, decision)), TeamWireMessage::TeamDispatchOffer { dispatch_id, .. }) =
            (recovery, offer)
        {
            write_team_wire_message(
                &mut send,
                &TeamWireMessage::TeamDispatchResponse {
                    dispatch_id: *dispatch_id,
                    decision: decision.clone(),
                    resume_offsets: Vec::new(),
                },
            )
            .await
            .map_err(|e| TeamOfferAttemptError::StreamFailed(e.to_string()))?;
        }
        send.finish().map_err(|e| {
            if conn.close_reason().is_some() {
                TeamOfferAttemptError::ConnectionLost(e.to_string())
            } else {
                TeamOfferAttemptError::StreamFailed(e.to_string())
            }
        })?;

        let mut len_buf = [0u8; 4];
        match recv.read_exact(&mut len_buf).await {
            Ok(()) => {}
            Err(quinn::ReadExactError::ReadError(quinn::ReadError::ConnectionLost(ce))) => {
                return Err(TeamOfferAttemptError::ConnectionLost(ce.to_string()));
            }
            Err(other) if conn.close_reason().is_some() => {
                return Err(TeamOfferAttemptError::ConnectionLost(other.to_string()));
            }
            Err(other) => {
                return Err(TeamOfferAttemptError::StreamFailed(other.to_string()));
            }
        }
        let len = u32::from_be_bytes(len_buf) as usize;
        if len > MAX_FRAME_SIZE {
            return Err(TeamOfferAttemptError::StreamFailed(format!(
                "team offer reply frame too large: {len}"
            )));
        }
        let mut payload = vec![0u8; len];
        match recv.read_exact(&mut payload).await {
            Ok(()) => {}
            Err(quinn::ReadExactError::ReadError(quinn::ReadError::ConnectionLost(ce))) => {
                return Err(TeamOfferAttemptError::ConnectionLost(ce.to_string()));
            }
            Err(other) if conn.close_reason().is_some() => {
                return Err(TeamOfferAttemptError::ConnectionLost(other.to_string()));
            }
            Err(other) => {
                return Err(TeamOfferAttemptError::StreamFailed(other.to_string()));
            }
        }
        if let (Some((engine, peer, _)), TeamWireMessage::TeamDispatchOffer {
            team_circle_id, dispatch_id, ..
        }) = (recovery, offer) {
            engine.decode_team_control(&payload, *team_circle_id, peer, Some(*dispatch_id))
                .map_err(|e| TeamOfferAttemptError::StreamFailed(e.to_string()))
        } else {
            decode_team_payload(&payload)
                .map_err(|e| TeamOfferAttemptError::StreamFailed(e.to_string()))
        }
    };

    match timeout(TEAM_HANDSHAKE_TIMEOUT, fut).await {
        Ok(res) => res,
        Err(_) => {
            if conn.close_reason().is_some() {
                Err(TeamOfferAttemptError::ConnectionLost(
                    "team offer timed out on closed connection".into(),
                ))
            } else {
                Err(TeamOfferAttemptError::StreamFailed(
                    "team offer timed out on healthy connection".into(),
                ))
            }
        }
    }
}

async fn send_team_message_on_conn(
    conn: &quinn::Connection,
    msg: &TeamWireMessage,
) -> Result<(), NetworkError> {
    const TEAM_CTRL_IO_TIMEOUT: Duration = Duration::from_secs(10);
    timeout(TEAM_CTRL_IO_TIMEOUT, async {
        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| NetworkError::Quic(e.to_string()))?;
        send.set_priority(crate::transfer::STREAM_PRIORITY_URGENT)
            .map_err(|e| NetworkError::Quic(e.to_string()))?;
        write_team_wire_message(&mut send, msg).await?;
        send.finish()
            .map_err(|e| NetworkError::Quic(e.to_string()))?;
        // Await peer stream completion (`send.finish()` after processing) so:
        // 1. Revocation / Leave / Dissolve notices are durably applied before `conn.close()`.
        // 2. Sequential `TeamEpochUpdate` -> `TeamKeyGrant` sends never reorder across streams.
        // Review #5: Propagate stream errors instead of discarding them!
        recv.read_to_end(64)
            .await
            .map_err(|e| match e {
                quinn::ReadToEndError::Read(quinn::ReadError::Reset(code))
                    if code == TEAM_DISPATCH_CLOSED.into() => NetworkError::TeamDispatchClosed,
                err => NetworkError::Quic(err.to_string()),
            })?;
        Ok(())
    })
    .await
    .map_err(|_| NetworkError::Quic("team control message timed out".into()))?
}

#[tokio::test]
async fn live_peer_recovers_missing_admission_and_rotated_key_after_failed_join() {
    check_live_revocation(false).await;
}

#[tokio::test]
async fn live_peer_honours_revocation_despite_a_concurrent_profile_update() {
    check_live_revocation(true).await;
}

#[cfg(test)]
async fn revocation_fixture(dir: &tempfile::TempDir) -> [Arc<UniSyncEngine>; 3] {
    let start = |name: &str| {
        let mut cfg = EngineConfig::default_for(dir.path().join(name), name.into(), PlatformKind::Linux);
        cfg.bind_addr = "127.0.0.1:0".parse().unwrap();
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        UniSyncEngine::start(cfg)
    };
    [start("Host").await.unwrap(), start("Peer").await.unwrap(), start("Guest").await.unwrap()]
}

#[tokio::test]
async fn opposite_dials_keep_the_same_team_connection_and_bound_retries() {
    let dir = tempfile::tempdir().unwrap();
    let [host, peer, guest] = revocation_fixture(&dir).await;
    let team = host.create_team_circle(CreateTeamCircleParams::default()).unwrap();
    let tid = team.team_circle_id;
    peer.join_team_circle_room_code(tid, host.local_quic_addr(), &team.room_code.unwrap()).await.unwrap();
    let (first, second) = if host.device_id().0 < peer.device_id().0 {
        (&host, &peer)
    } else {
        (&peer, &host)
    };
    // Force the losing direction to register last at both endpoints.
    for (from, to) in [(first, second), (second, first)] {
        let key = to.local_profile().ed25519_pub;
        let conn = from.quic.connect_team_peer(to.local_quic_addr(), tid, key).await.unwrap();
        from.perform_outbound_team_hello(&conn, to.device_id(), key, tid, 0.1).await.unwrap();
    }
    for (from, to, outbound) in [(first, second, true), (second, first, false)] {
        let links = from.team_runtime.team_links.read().await;
        let link = &links[&(to.device_id(), tid)];
        assert_eq!(link.latency_ms.is_some(), outbound);
        assert!(!link.is_closed());
    }

    // Only the second endpoint has forgotten the primary. The first still
    // has an authenticated, transport-live connection with no Team reader.
    let silent = crate::network::QuicTransport::bind_with_teams(
        "127.0.0.1:0".parse().unwrap(), second.identity.clone(),
        Arc::new(RwLock::new(None)), second.team_circles.clone(),
    ).unwrap();
    let key = second.local_profile().ed25519_pub;
    let (stale, silent_peer) = tokio::join!(
        first.quic.connect_team_peer(silent.local_addr(), tid, key),
        async { silent.endpoint().accept().await.unwrap().await.unwrap() }
    );
    let stale = stale.unwrap();
    first.team_runtime.team_links.write().await.get_mut(&(second.device_id(), tid)).unwrap().conn =
        stale.clone();
    second.team_runtime.team_links.write().await.remove(&(first.device_id(), tid));
    let key = first.local_profile().ed25519_pub;
    let reverse = second.quic.connect_team_peer(first.local_quic_addr(), tid, key).await.unwrap();
    second.perform_outbound_team_hello(&reverse, first.device_id(), key, tid, 0.1).await.unwrap();
    timeout(Duration::from_secs(10), async {
        loop {
            let conn = first.ensure_team_connected(second.device_id(), tid).await.unwrap();
            if conn.stable_id() != stale.stable_id() {
                assert!(first.check_team_connection(&conn, tid).await);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();
    assert!(silent_peer.close_reason().is_none());
    let rt = &host.team_runtime;
    let slot = rt.dial_slot(peer.device_id(), tid);
    assert!(Arc::ptr_eq(&slot, &rt.dial_slot(peer.device_id(), tid)));
    assert!(!Arc::ptr_eq(&slot, &rt.dial_slot(guest.device_id(), tid)));
    let claims: Vec<_> = (0..TEAM_RETRIES_PER_KIND)
        .map(|i| rt.claim_retry(DispatchId(Uuid::now_v7()), TeamRetryKind::Response, DeviceId([i as u8; 16])).unwrap())
        .collect();
    let id = DispatchId(Uuid::now_v7());
    assert!(rt.claim_retry(id, TeamRetryKind::Response, peer.device_id()).is_none());
    assert!(rt.claim_retry(id, TeamRetryKind::Offer, peer.device_id()).is_some());
    let retry = claims[0].id;
    assert!(rt.claim_retry(retry, TeamRetryKind::Offer, peer.device_id()).is_none());
    drop(claims);
    assert!(rt.claim_retry(retry, TeamRetryKind::Response, peer.device_id()).is_some());
    host.shutdown();
    peer.shutdown();
    guest.shutdown();
}

#[tokio::test]
async fn queued_offer_preserves_consent_while_batch_is_being_published() {
    let dir = tempfile::tempdir().unwrap();
    let [host, peer, guest] = revocation_fixture(&dir).await;
    let team = host.create_team_circle(CreateTeamCircleParams::default()).unwrap();
    let tid = team.team_circle_id;
    peer.join_team_circle_room_code(tid, host.local_quic_addr(), &team.room_code.unwrap())
        .await.unwrap();
    let item = host.capture_manual_text("queued consent".into(), None, None,
        &ClipboardProbe::default()).await.unwrap().unwrap();
    let plan = TeamDispatchPlan {
        team_circle_id: tid,
        ttl_secs: 14_400,
        routes: vec![TeamDispatchRoute {
            recipient_user_id: peer.user_identity().user_id,
            recipient_device_ids: vec![peer.device_id()],
            item_ids: vec![item.id],
            note: None,
            overridden_secret_item_ids: vec![],
        }],
    };
    let (persisted, row) = oneshot::channel();
    let (resume, paused) = oneshot::channel();
    *host.team_runtime.dispatch_publication_pause.lock().unwrap() =
        Some(DispatchPublicationPause { persisted, resume: paused });
    let sender = host.clone();
    let submitting = tokio::spawn(async move { sender.dispatch_team_batch(plan).await });
    let id = timeout(Duration::from_secs(10), row).await.unwrap().unwrap();
    host.flush_queued_team_dispatches_for(peer.device_id(), tid).await;
    timeout(Duration::from_secs(10), async {
        while host.storage.get_team_dispatch(id).unwrap().unwrap().status
            != TeamDispatchStatus::AwaitingConsent
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.expect("queue worker delivered the offer before the batch was published");
    resume.send(()).unwrap();
    let batch = submitting.await.unwrap().unwrap();
    assert_eq!(batch.device_receipts[0].dispatch_id, id);
    assert!(host.team_runtime.outgoing_dispatches.lock().unwrap()[&id]
        .consent_tx.as_ref().is_some_and(|tx| !tx.is_closed()));
    assert_eq!(batch.device_receipts[0].status, TeamDispatchStatus::AwaitingConsent);
    peer.respond_team_offer(id, TeamOfferAction::AcceptAll, None, false).await.unwrap();
    timeout(Duration::from_secs(10), async {
        while host.storage.get_team_dispatch(id).unwrap().unwrap().status
            != TeamDispatchStatus::AcceptedVerified
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.expect("sender verified the accepted offer");
    assert_eq!(peer.list_team_inbox(Some(tid)).unwrap().len(), 1);
    host.shutdown();
    peer.shutdown();
    guest.shutdown();
}

#[tokio::test]
async fn blocked_peer_leaves_capacity_and_unlimited_consent_resumes_without_a_waiter() {
    let dir = tempfile::tempdir().unwrap();
    let [host, healthy, stalled] = revocation_fixture(&dir).await;
    let team = host.create_team_circle(CreateTeamCircleParams {
        ttl_mode: TeamTtlMode::Persistent,
        ..Default::default()
    }).unwrap();
    let tid = team.team_circle_id;
    let code = team.room_code.unwrap();
    for peer in [&healthy, &stalled] {
        peer.join_team_circle_room_code(tid, host.local_quic_addr(), &code).await.unwrap();
    }
    let item = host.capture_manual_text("delayed consent".into(), None, None,
        &ClipboardProbe::default()).await.unwrap().unwrap();
    let plan = |peer: &UniSyncEngine| TeamDispatchPlan {
        team_circle_id: tid,
        ttl_secs: 0,
        routes: vec![TeamDispatchRoute {
            recipient_user_id: peer.user_identity().user_id,
            recipient_device_ids: vec![peer.device_id()],
            item_ids: vec![item.id],
            note: None,
            overridden_secret_item_ids: vec![],
        }],
    };
    // Hold the real dial slot across all attempts. No OS routing or arbitrary
    // timeout is needed to keep the unavailable device from making progress.
    let slot = host.team_runtime.dial_slot(stalled.device_id(), tid);
    let held = slot.lock().await;
    for _ in 0..TEAM_RETRIES_PER_KIND {
        host.dispatch_team_batch(plan(&stalled)).await.unwrap();
    }
    assert_eq!(host.team_runtime.retrying.lock().unwrap().len(), TEAM_RETRIES_PER_KIND / 4);
    let batch = host.dispatch_team_batch(plan(&healthy)).await.unwrap();
    let id = batch.device_receipts[0].dispatch_id;
    timeout(Duration::from_secs(10), async {
        loop {
            let row = host.storage.get_team_dispatch(id).unwrap().unwrap();
            assert!(row.expires_at_ms.is_none());
            if row.status == TeamDispatchStatus::AwaitingConsent
                && !host.team_runtime.inflight_outgoing_dispatches.lock().unwrap().contains(&id)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();
    assert!(!host.team_runtime.outgoing_dispatches.lock().unwrap().contains_key(&id));
    // Ambiguous replies and stream timeouts release their reservations
    // before another attempt to the same peer needs to start.
    for _ in 0..TEAM_RECEIPTS_PER_PEER {
        let old = DispatchId::new();
        let _attempt = ReceiptAttempt(&host.team_runtime.unstaged_receipts, old);
        assert!(host.reserve_team_receipt(old, healthy.device_id()));
    }
    assert!(host.team_runtime.unstaged_receipts.lock().unwrap().is_empty());
    // Active transfers to a stalled peer stay capped independently.
    for _ in 0..TEAM_RECEIPTS_PER_PEER {
        assert!(host.reserve_team_receipt(DispatchId::new(), stalled.device_id()));
    }
    assert!(!host.reserve_team_receipt(DispatchId::new(), stalled.device_id()));
    healthy.respond_team_offer(id, TeamOfferAction::AcceptAll, None, false).await.unwrap();
    timeout(Duration::from_secs(10), async {
        while host.storage.get_team_dispatch(id).unwrap().unwrap().status != TeamDispatchStatus::AcceptedVerified {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();
    assert!(slot.try_lock().is_err());
    host.shutdown();
    drop(held);
    healthy.shutdown();
    stalled.shutdown();
}

#[tokio::test]
async fn shutdown_journals_a_verified_receipt_before_the_retry_sweep() {
    exercise_shutdown_receipt(false, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn shutdown_drains_an_already_decoded_completion_before_flushing() {
    exercise_shutdown_receipt(true, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn recovery_reply_survives_shutdown_then_offline_restart_after_expiry() {
    exercise_shutdown_receipt(true, true).await;
}

#[cfg(test)]
async fn exercise_shutdown_receipt(pause_decode: bool, recovery: bool) {
    let dir = tempfile::tempdir().unwrap();
    let [host, peer, other] = revocation_fixture(&dir).await;
    let team = host.create_team_circle(CreateTeamCircleParams {
        ttl_mode: TeamTtlMode::Persistent,
        ..Default::default()
    }).unwrap();
    let tid = team.team_circle_id;
    peer.join_team_circle_room_code(tid, host.local_quic_addr(), &team.room_code.unwrap()).await.unwrap();
    let item = host.capture_manual_text("shutdown handoff".into(), None, None, &ClipboardProbe::default())
        .await.unwrap().unwrap();
    let batch = host.dispatch_team_batch(TeamDispatchPlan {
        team_circle_id: tid,
        ttl_secs: 600,
        routes: vec![TeamDispatchRoute {
            recipient_user_id: peer.user_identity().user_id,
            recipient_device_ids: vec![peer.device_id()],
            item_ids: vec![item.id],
            note: None,
            overridden_secret_item_ids: vec![],
        }],
    }).await.unwrap();
    let id = batch.device_receipts[0].dispatch_id;
    timeout(Duration::from_secs(10), async {
        while peer.list_pending_team_offers().is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();
    let digest = if pause_decode {
        host.storage.with_conn(|db| {
            db.execute_batch("CREATE TEMP TABLE attempts (n INTEGER);
                INSERT INTO attempts VALUES(0);
                CREATE TEMP TRIGGER first_write BEFORE INSERT ON team_pending_receipts
                BEGIN
                    UPDATE attempts SET n=n+1;
                    SELECT RAISE(FAIL, 'first staging fault') WHERE (SELECT n FROM attempts)=1;
                END")?;
            Ok(())
        }).unwrap();
        let (decoded, seen) = oneshot::channel();
        let (release, resume) = std::sync::mpsc::channel();
        *host.team_runtime.receipt_pause.lock().unwrap() = Some(ReceiptPause { recovery, decoded, resume });
        peer.respond_team_offer(id, TeamOfferAction::AcceptAll, None, false).await.unwrap();
        let digest = timeout(Duration::from_secs(20), seen).await.unwrap().unwrap();
        assert!(host.team_runtime.receipt_handlers.try_write().is_err());
        let mut stopping = host.shutdown_tx.subscribe();
        let closing = host.clone();
        let done = tokio::task::spawn_blocking(move || closing.shutdown());
        timeout(Duration::from_secs(10), stopping.recv()).await.unwrap().unwrap();
        assert!(!done.is_finished());
        release.send(()).unwrap();
        done.await.unwrap();
        assert_eq!(host.storage.with_conn(|db| {
            Ok(db.query_row("SELECT n FROM attempts", [], |r| r.get::<_, i64>(0))?)
        }).unwrap(), 2);
        digest
    } else {
        host.storage.with_conn(|db| {
            db.execute_batch("CREATE TEMP TRIGGER fail_staging BEFORE INSERT ON team_pending_receipts
                BEGIN SELECT RAISE(ABORT, 'staging unavailable'); END")?;
            Ok(())
        }).unwrap();
        peer.respond_team_offer(id, TeamOfferAction::AcceptAll, None, false).await.unwrap();
        timeout(Duration::from_secs(10), async {
            while host.unstaged_receipt(id).is_none() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.unwrap();
        let digest = host.unstaged_receipt(id).unwrap();
        assert!(host.storage.pending_team_receipt(id).unwrap().is_none());
        // The first insert failed. Move expiry between validation and the
        // retry, then exercise both paths while writes still fail.
        let (_, verified_at) = host.team_runtime.unstaged_receipts.lock().unwrap()[&id].digest.unwrap();
        let deadline = verified_at + 1;
        host.storage.with_conn(|db| {
            db.execute("UPDATE team_dispatches SET expires_at_ms=?2 WHERE dispatch_id=?1",
                rusqlite::params![id.0.to_string(), deadline as i64])?;
            Ok(())
        }).unwrap();
        timeout(Duration::from_secs(2), async {
            while now_unix_ms() <= deadline {
                tokio::task::yield_now().await;
            }
        }).await.unwrap();
        host.purge_expired_team_state();
        assert!(!host.dispatch_recipient_current(&host.storage.get_team_dispatch(id).unwrap().unwrap()));
        host.flush_all_queued_team_dispatches().await;
        assert!(!host.dispatch_finished(id));
        assert_eq!(host.unstaged_receipt(id), Some(digest));
        assert!(host.storage.pending_team_receipt(id).unwrap().is_none());
        host.storage.with_conn(|db| {
            db.execute_batch("DROP TRIGGER fail_staging")?;
            Ok(())
        }).unwrap();
        // No yield or retry sweep between recovery of the disk and shutdown.
        host.shutdown();
        digest
    };
    peer.shutdown();
    other.shutdown();
    assert_eq!(host.storage.pending_team_receipt(id).unwrap(), Some(digest));
    if recovery {
        // Advance this deadline across the offline interval, after the
        // validated receipt was journaled and before the startup sweep.
        let verified_at = host.storage.with_conn(|db| {
            Ok(db.query_row("SELECT verified_at_ms FROM team_pending_receipts WHERE dispatch_id=?1",
                [id.0.to_string()], |r| r.get::<_, i64>(0))?)
        }).unwrap();
        let deadline = u64::try_from(verified_at).unwrap() + 1;
        host.storage.with_conn(|db| {
            db.execute("UPDATE team_dispatches SET expires_at_ms=?2 WHERE dispatch_id=?1",
                rusqlite::params![id.0.to_string(), deadline as i64])?;
            Ok(())
        }).unwrap();
        timeout(Duration::from_secs(2), async {
            while now_unix_ms() <= deadline {
                tokio::task::yield_now().await;
            }
        }).await.unwrap();
        assert!(!host.storage.remember_team_receipt(id, &digest, deadline).unwrap());
        assert!(!host.storage.update_team_dispatch_status(id, TeamDispatchStatus::Expired, None, now_unix_ms()).unwrap());
    }
    let mut cfg = host.config.read().unwrap().clone();
    cfg.bind_addr = "127.0.0.1:0".parse().unwrap();
    drop(host);
    let restarted = UniSyncEngine::start(cfg).await.unwrap();
    timeout(Duration::from_secs(12), async {
        loop {
            let row = restarted.storage.get_team_dispatch(id).unwrap().unwrap();
            if row.status == TeamDispatchStatus::AcceptedVerified {
                assert_eq!(row.aggregate_blake3, Some(digest));
                assert!(restarted.storage.pending_team_receipt(id).unwrap().is_none());
                assert_eq!(restarted.storage.list_dispatch_items(id).unwrap()[0].decision,
                           TeamDispatchItemDecision::Verified);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();
    restarted.shutdown();
}

#[test]
fn durable_consent_retries_a_failed_stream_commit_and_binds_late_payloads() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build().unwrap()
        .block_on(exercise_late_team_decisions());
}

#[cfg(test)]
async fn exercise_late_team_decisions() {
    let dir = tempfile::tempdir().unwrap();
    let [host, peer, guest] = revocation_fixture(&dir).await;
    let team = host.create_team_circle(CreateTeamCircleParams {
        ttl_mode: TeamTtlMode::Persistent,
        ..Default::default()
    }).unwrap();
    let tid = team.team_circle_id;
    peer.join_team_circle_room_code(tid, host.local_quic_addr(), &team.room_code.unwrap()).await.unwrap();

    for (label, expected) in [
        ("retry", TeamDispatchStatus::AcceptedVerified),
        ("edited", TeamDispatchStatus::Failed),
        ("finite edit", TeamDispatchStatus::Failed),
        ("finite deletion", TeamDispatchStatus::Failed),
        ("finite focus", TeamDispatchStatus::Failed),
        ("finite expiry", TeamDispatchStatus::Expired),
        ("finite in transit", TeamDispatchStatus::Expired),
        ("finite lost reset", TeamDispatchStatus::Expired),
        ("expired legacy", TeamDispatchStatus::Expired),
        ("gone", TeamDispatchStatus::Declined),
        ("legacy", TeamDispatchStatus::Failed),
        ("receipt", TeamDispatchStatus::AcceptedVerified),
    ] {
        let item = host.capture_manual_text(label.into(), None, None, &ClipboardProbe::default())
            .await.unwrap().unwrap();
        let retry = label == "retry";
        let finite = retry || label.starts_with("finite");
        let batch = host.dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: if finite { 600 } else { 0 },
            routes: vec![TeamDispatchRoute {
                recipient_user_id: peer.user_identity().user_id,
                recipient_device_ids: vec![peer.device_id()],
                item_ids: vec![item.id],
                note: None,
                overridden_secret_item_ids: vec![],
            }],
        }).await.unwrap();
        let id = batch.device_receipts[0].dispatch_id;
        let owned = || host.team_runtime.inflight_outgoing_dispatches.lock().unwrap().contains(&id);
        let status = || host.storage.get_team_dispatch(id).unwrap().unwrap().status;
        timeout(Duration::from_secs(10), async {
            while status() != TeamDispatchStatus::AwaitingConsent || owned() != finite {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.unwrap();
        if label == "expired legacy" {
            let now = now_unix_ms();
            host.storage.with_conn(|db| {
                db.execute("DELETE FROM team_dispatch_payloads WHERE dispatch_id=?1", [id.0.to_string()])?;
                db.execute("UPDATE team_dispatches SET expires_at_ms=?2 WHERE dispatch_id=?1",
                    rusqlite::params![id.0.to_string(), now as i64])?;
                Ok(())
            }).unwrap();
            host.storage.retire_unbound_team_offers(host.device_id(), now).unwrap();
            host.purge_expired_team_state();
            assert_eq!(status(), TeamDispatchStatus::Expired);
            peer.cancel_team_dispatch(id).await.unwrap();
            continue;
        }
        if label == "legacy" {
            // Start with a displayed offer. A closure must trigger a new
            // snapshot after removing it even if the link stays connected.
            assert!(peer.list_pending_team_offers().iter().any(|o| o.dispatch_id == id));
            let mut events = peer.subscribe();
            // Simulate a pending pre-upgrade offer. No consent or payload was sent.
            host.storage.with_conn(|db| {
                db.execute("DELETE FROM team_dispatch_payloads WHERE dispatch_id=?1", [id.0.to_string()])?;
                Ok(())
            }).unwrap();
            host.storage.retire_unbound_team_offers(host.device_id(), now_unix_ms()).unwrap();
            let row = host.storage.get_team_dispatch(id).unwrap().unwrap();
            assert_eq!(row.status, TeamDispatchStatus::Failed);
            assert!(row.error_reason.unwrap().contains("predates this upgrade"));
            host.flush_all_queued_team_dispatches().await;
            timeout(Duration::from_secs(10), async {
                while peer.storage.get_team_dispatch(id).unwrap().unwrap().status != TeamDispatchStatus::Cancelled {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }).await.unwrap();
            timeout(Duration::from_secs(5), async {
                while !matches!(events.recv().await.unwrap(), EngineEvent::TeamCirclesChanged) {}
            }).await.unwrap();
            assert!(peer.list_pending_team_offers().is_empty());
            continue;
        }
        let mut resume_grant = None;
        let action = match label {
            "receipt" => {
                host.storage.with_conn(|db| {
                    // RAISE(FAIL) preserves the counter update in this autocommit
                    // statement. Keep blocking inserts until the peer is offline.
                    db.execute_batch("CREATE TEMP TABLE receipt_attempts (n INTEGER);
                        INSERT INTO receipt_attempts VALUES(0);
                        CREATE TEMP TRIGGER fail_staging BEFORE INSERT ON team_pending_receipts
                        BEGIN
                            UPDATE receipt_attempts SET n=n+1;
                            SELECT RAISE(FAIL, 'transient staging fault');
                        END;
                        CREATE TEMP TRIGGER fail_receipt AFTER UPDATE OF status ON team_dispatches
                        WHEN NEW.status='accepted_verified' BEGIN SELECT RAISE(ABORT, 'fault'); END")?;
                    Ok(())
                }).unwrap();
                TeamOfferAction::AcceptAll
            }
            "retry" => {
                host.storage.with_conn(|db| {
                    db.execute_batch("CREATE TEMP TRIGGER fail_grants AFTER UPDATE OF status ON team_dispatches
                        WHEN NEW.status='streaming' BEGIN SELECT RAISE(ABORT, 'fault'); END")?;
                    Ok(())
                }).unwrap();
                TeamOfferAction::AcceptAll
            }
            "finite focus" | "finite expiry" | "finite in transit" | "finite lost reset" => {
                assert_eq!(host.storage.get_item_space(item.id).unwrap().unwrap().0, SpaceId::Personal);
                // Occupy the only blocking worker before consent. On this
                // single-thread runtime, observing the reservation means
                // the async owner has queued the grant and yielded.
                let (release, wait) = std::sync::mpsc::channel();
                let (started, ready) = oneshot::channel();
                tokio::task::spawn_blocking(move || {
                    let _ = started.send(());
                    let _ = wait.recv_timeout(Duration::from_secs(15));
                });
                ready.await.unwrap();
                resume_grant = Some(release);
                TeamOfferAction::AcceptAll
            }
            "finite edit" => {
                assert!(host.set_ocr_text(item.id, "later annotation".into()).await.unwrap());
                TeamOfferAction::AcceptAll
            }
            "finite deletion" => {
                assert!(host.delete_item(item.id, true).await.unwrap());
                TeamOfferAction::AcceptAll
            }
            "edited" => {
                // The first closing message must not get FIN on a failed save.
                peer.storage.with_conn(|db| {
                    db.execute_batch("CREATE TEMP TRIGGER fail_close AFTER UPDATE OF status ON team_dispatches
                        WHEN NEW.status='cancelled' BEGIN SELECT RAISE(ABORT, 'fault'); END")?;
                    Ok(())
                }).unwrap();
                assert!(host.set_ocr_text(item.id, "post-review OCR".into()).await.unwrap());
                TeamOfferAction::AcceptAll
            }
            _ => {
                assert!(host.delete_item(item.id, true).await.unwrap());
                TeamOfferAction::Decline
            }
        };
        peer.respond_team_offer(id, action, None, false).await.unwrap();
        if let Some(release) = resume_grant {
            timeout(Duration::from_secs(10), async {
                while !host.team_runtime.unstaged_receipts.lock().unwrap().contains_key(&id) {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }).await.unwrap();
            if matches!(label, "finite in transit" | "finite lost reset") {
                peer.team_runtime.lose_expiry_reset.store(label == "finite lost reset", Ordering::Release);
                // Advance the receiver clock for this collector only, after
                // accepting and before the blocked sender can send inline.
                let mut collectors = peer.team_runtime.incoming_collectors.lock().unwrap();
                collectors.get_mut(&id).unwrap().expires_at_ms = Some(now_unix_ms() - 1);
            } else if label == "finite expiry" {
                // Advance just this dispatch past its deadline while the
                // grant is queued. Do not wait for a periodic expiry sweep.
                host.storage.with_conn(|db| {
                    db.execute("UPDATE team_dispatches SET expires_at_ms=?2 WHERE dispatch_id=?1",
                        rusqlite::params![id.0.to_string(), now_unix_ms() as i64 - 1])?;
                    Ok(())
                }).unwrap();
            } else {
                host.set_work_safe(true).unwrap();
            }
            release.send(()).unwrap();
        }
        if label == "edited" {
            timeout(Duration::from_secs(10), async {
                loop {
                    let attempted = host.storage.with_conn(|db| Ok(db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM team_dispatch_closures WHERE dispatch_id=?1 AND attempted_ms>0)",
                        [id.0.to_string()], |r| r.get::<_, bool>(0),
                    )?)).unwrap();
                    if attempted && !host.team_runtime.retrying.lock().unwrap().contains_key(&id) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }).await.unwrap();
            assert!(peer.storage.team_response_confirmed(id).unwrap());
            assert_eq!(peer.storage.get_team_dispatch(id).unwrap().unwrap().status, TeamDispatchStatus::Streaming);
            let conn = host.ensure_team_connected(peer.device_id(), tid).await.unwrap();
            conn.close(0u32.into(), b"restart link");
            peer.storage.with_conn(|db| {
                db.execute_batch("DROP TRIGGER fail_close")?;
                Ok(())
            }).unwrap();
            let new_conn = host.ensure_team_connected(peer.device_id(), tid).await.unwrap();
            assert_ne!(conn.stable_id(), new_conn.stable_id());
        }
        if label == "receipt" {
            timeout(Duration::from_secs(10), async {
                while status() != TeamDispatchStatus::QueuedOffline || owned() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }).await.unwrap();
            assert_eq!(peer.storage.get_team_dispatch(id).unwrap().unwrap().status, TeamDispatchStatus::AcceptedVerified);
            assert!(host.unstaged_receipt(id).is_some());
            assert!(host.storage.pending_team_receipt(id).unwrap().is_none());
            peer.shutdown();
            // Model an ACK delayed until after the ambiguous stream owner
            // returned. Fill every other slot before replaying the exact
            // verified receipt while the journal is still unavailable.
            let digest = host.unstaged_receipt(id).unwrap();
            let verified = [(0, item.content_hash)];
            assert_eq!(compute_aggregate_blake3(&verified), digest);
            {
                let mut queue = host.team_runtime.unstaged_receipts.lock().unwrap();
                queue.get_mut(&id).unwrap().digest = None;
                while queue.len() < TEAM_RECEIPT_CAPACITY {
                    let peer = DeviceId([(queue.len() / TEAM_RECEIPTS_PER_PEER) as u8; 16]);
                    queue.insert(DispatchId::new(), ReceiptSlot { peer, digest: None });
                }
            }
            assert!(!host.reserve_team_receipt(DispatchId::new(), peer.device_id()));
            assert!(host.reserve_team_receipt(id, peer.device_id()));
            assert!(host.stage_outgoing_receipt(id, tid, peer.device_id(), &verified, &digest).is_err());
            assert_eq!(host.unstaged_receipt(id), Some(digest));
            host.team_runtime.unstaged_receipts.lock().unwrap().retain(|key, _| *key == id);
            // Repeat beyond the previous two six-write ACK retry budgets.
            // Neither peer reconciliation nor a new grant may be attempted.
            let failures = || host.storage.with_conn(|db| {
                Ok(db.query_row("SELECT n FROM receipt_attempts", [], |r| r.get::<_, i64>(0))?)
            }).unwrap();
            timeout(Duration::from_secs(10), async {
                while failures() < 13 || owned() {
                    host.flush_all_queued_team_dispatches().await;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }).await.unwrap();
            assert_eq!(status(), TeamDispatchStatus::QueuedOffline);
            assert!(host.unstaged_receipt(id).is_some());
            // Reproduce a delayed completion after the receiver has agreed
            // to resume, before the fresh source can be revalidated.
            assert!(host.transition_team_dispatch(id, TeamDispatchStatus::AwaitingConsent, None).unwrap());
            assert!(host.delete_item(item.id, true).await.unwrap());
            host.storage.with_conn(|db| {
                db.execute_batch("DROP TRIGGER fail_staging; DROP TABLE receipt_attempts")?;
                Ok(())
            }).unwrap();
            let row = host.storage.get_team_dispatch(id).unwrap().unwrap();
            assert_eq!(row.status, TeamDispatchStatus::AwaitingConsent);
            assert!(host.stage_outgoing_receipt(id, tid, peer.device_id(), &verified, &digest).unwrap());
            let items = host.storage.list_dispatch_items(id).unwrap();
            assert!(host.finish_recovered_receipt(
                &row, &items, Some(&TeamConsentDecision::AcceptAll), Some((TeamDispatchStatus::Failed, "source removed during retry"))
            ));
            timeout(Duration::from_secs(10), async {
                while host.storage.pending_team_receipt(id).unwrap().is_none() || owned() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }).await.unwrap();
            assert!(host.unstaged_receipt(id).is_none());
            host.storage.with_conn(|db| {
                db.execute_batch("DROP TRIGGER fail_receipt")?;
                Ok(())
            }).unwrap();
            host.flush_all_queued_team_dispatches().await;
        }
        if retry {
            timeout(Duration::from_secs(10), async {
                while owned() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }).await.unwrap();
            assert!(host.storage.team_consent(id).unwrap().is_some());
            assert!(peer.storage.team_response_confirmed(id).unwrap());
            assert_eq!(host.storage.list_dispatch_items(id).unwrap()[0].decision, TeamDispatchItemDecision::Pending);
            assert_ne!(status(), TeamDispatchStatus::Streaming);
            host.storage.with_conn(|db| {
                db.execute_batch("DROP TRIGGER fail_grants")?;
                Ok(())
            }).unwrap();
            host.flush_all_queued_team_dispatches().await;
        }
        timeout(Duration::from_secs(12), async {
            while status() != expected || (expected == TeamDispatchStatus::Failed &&
                peer.storage.get_team_dispatch(id).unwrap().unwrap().status != TeamDispatchStatus::Cancelled)
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.unwrap_or_else(|_| panic!("{label}: {:?}", status()));
        if label == "finite focus" {
            host.set_work_safe(false).unwrap();
            // Disabling the lock keeps Work selected. Restore the fixture's
            // original capture destination for the next decision.
            host.set_active_space_scope(super::spaces::SpaceScope::Personal).unwrap();
            // The next clips stay Personal. Without Spaces they need no review.
            host.set_spaces_enabled(false).unwrap();
        } else if matches!(label, "finite in transit" | "finite lost reset") {
            assert!(!peer.team_runtime.lose_expiry_reset.load(Ordering::Acquire));
            for engine in [&host, &peer] {
                let expired = engine.storage.get_team_dispatch(id).unwrap().unwrap();
                assert_eq!(expired.status, TeamDispatchStatus::Expired);
                assert!(expired.error_reason.is_none());
            }
        } else if label == "finite expiry" {
            let expired = host.storage.get_team_dispatch(id).unwrap().unwrap();
            assert_eq!(expired.accepted_items, 0);
            assert!(!expired.error_reason.as_deref().unwrap_or_default().contains("payload changed"));
        }
        assert_eq!(peer.list_team_inbox(Some(tid)).unwrap().len(), if label == "receipt" { 2 } else { 1 });
    }
    host.shutdown();
    peer.shutdown();
    guest.shutdown();
}

#[tokio::test]
async fn failed_epoch_commit_resets_the_stream_and_allows_retry() {
    let dir = tempfile::tempdir().unwrap();
    let [host, peer, guest] = revocation_fixture(&dir).await;
    let team = host.create_team_circle(CreateTeamCircleParams::default()).unwrap();
    let tid = team.team_circle_id;
    peer.join_team_circle_room_code(tid, host.local_quic_addr(), &team.room_code.unwrap()).await.unwrap();
    let conn = host.ensure_team_connected(peer.device_id(), tid).await.unwrap();
    let mut staged = host.team_circles.read().unwrap().get(&tid).unwrap().clone();
    let old = staged.current_epoch();
    let mut policy = staged.policy().clone();
    policy.join_policy = TeamJoinPolicy::Locked;
    let msg = TeamWireMessage::TeamEpochUpdate(
        staged.update_policy(&host.identity, policy, now_unix_ms()).unwrap()
    );
    peer.storage.with_conn(|db| {
        db.execute_batch("CREATE TEMP TRIGGER fail_save BEFORE INSERT ON team_circles
                          BEGIN SELECT RAISE(ABORT, 'fault'); END")?;
        Ok(())
    }).unwrap();
    assert!(send_team_message_on_conn(&conn, &msg).await.is_err());
    assert_eq!(peer.team_circles.read().unwrap().get(&tid).unwrap().current_epoch(), old);
    assert_eq!(peer.storage.load_team_circle_snapshot(tid).unwrap().unwrap().epoch_chain.len(), old as usize + 1);
    peer.storage.with_conn(|db| {
        db.execute_batch("DROP TRIGGER fail_save")?;
        Ok(())
    }).unwrap();
    send_team_message_on_conn(&conn, &msg).await.unwrap();
    assert_eq!(peer.team_circles.read().unwrap().get(&tid).unwrap().current_epoch(), old + 1);
    host.shutdown();
    peer.shutdown();
    guest.shutdown();
}

#[tokio::test]
async fn signed_departure_cancels_live_work_when_snapshot_save_fails() {
    let dir = tempfile::tempdir().unwrap();
    let [host, peer, guest] = revocation_fixture(&dir).await;
    let team = host.create_team_circle(CreateTeamCircleParams::default()).unwrap();
    let tid = team.team_circle_id;
    peer.join_team_circle_room_code(tid, host.local_quic_addr(), &team.room_code.unwrap()).await.unwrap();
    let conn = peer.ensure_team_connected(host.device_id(), tid).await.unwrap();
    let clip = host.capture_manual_text(
        "pending transfer".into(), None, None, &ClipboardProbe::default(),
    ).await.unwrap().unwrap();
    let batch = host.dispatch_team_batch(TeamDispatchPlan {
        team_circle_id: tid,
        ttl_secs: 300,
        routes: vec![TeamDispatchRoute {
            recipient_user_id: peer.user_identity().user_id,
            recipient_device_ids: vec![peer.device_id()],
            item_ids: vec![clip.id],
            note: None,
            overridden_secret_item_ids: vec![],
        }],
    }).await.unwrap();
    let id = batch.device_receipts[0].dispatch_id;
    timeout(Duration::from_secs(6), async {
        while peer.list_pending_team_offers().is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();
    let cancelled = host.team_runtime.outgoing_dispatches.lock().unwrap()[&id].cancel_flag.clone();
    // Pause manual acceptance exactly between the transaction and collector
    // installation. The outbox must keep the decision pending in this window.
    assert!(peer.storage.decide_team_offer(id, &TeamConsentDecision::AcceptAll, false, now_unix_ms()).unwrap());
    assert!(peer.deliver_team_response(id).await.is_err());
    assert!(host.storage.team_consent(id).unwrap().is_none());
    assert!(peer.storage.pending_team_responses(now_unix_ms()).unwrap().contains(&(id, host.device_id())));
    let mut circle = peer.team_circles.read().unwrap().get(&tid).unwrap().clone();
    // A finalizer detached its collector while this member was still active.
    let sender = peer.user_identity().user_id;
    assert!(host.team_peer_active(tid, sender, peer.device_id()));
    let leave = circle.leave_user(
        &peer.identity, &peer.team_runtime.user_keys.read().unwrap(), now_unix_ms(),
    ).unwrap();
    host.storage.with_conn(|db| {
        db.execute_batch("CREATE TEMP TRIGGER fail_removal BEFORE INSERT ON team_circles
                          BEGIN SELECT RAISE(ABORT, 'fault'); END")?;
        Ok(())
    }).unwrap();
    assert!(send_team_message_on_conn(&conn, &TeamWireMessage::TeamEpochUpdate(leave)).await.is_err());
    assert!(cancelled.load(Ordering::Acquire));
    assert!(host.with_active_team_sender(tid, sender, peer.device_id(), None, |_| {
        panic!("a stale finalizer must not enter the inbox transaction")
    }).is_none());
    assert!(!host.team_circles.read().unwrap().get(&tid).unwrap().is_active_device(&peer.device_id()));
    assert_eq!(host.storage.get_team_dispatch(id).unwrap().unwrap().status, TeamDispatchStatus::Cancelled);
    assert!(host.team_runtime.pending_governance.lock().unwrap().contains_key(&tid));
    assert_eq!(host.storage.pending_team_removals().unwrap().len(), 1);
    // Restart before the periodic retry can succeed. The fault only affects
    // the old SQLite connection. Startup must not authorize the stale roster.
    let original = host.device_id();
    let peer_id = peer.device_id();
    host.shutdown();
    drop(host);
    let mut cfg = EngineConfig::default_for(dir.path().join("Host"), "Host".into(), PlatformKind::Linux);
    cfg.bind_addr = "127.0.0.1:0".parse().unwrap();
    cfg.enable_mdns = false;
    cfg.enable_iroh = false;
    let restarted = UniSyncEngine::start(cfg).await.unwrap();
    assert_eq!(restarted.device_id(), original);
    assert!(!restarted.team_peer_active(tid, sender, peer_id));
    assert!(restarted.storage.pending_team_removals().unwrap().is_empty());
    let saved = restarted.storage.load_team_circle_snapshot(tid).unwrap().unwrap();
    assert!(!TeamCircleManager::from_snapshot(saved).unwrap().is_active_device(&peer_id));
    restarted.shutdown();
    peer.shutdown();
    guest.shutdown();
}

#[tokio::test]
async fn dispatch_presence_waits_for_concurrent_link_writer() {
    let dir = tempfile::tempdir().unwrap();
    let [host, peer, guest] = revocation_fixture(&dir).await;
    let team = host.create_team_circle(CreateTeamCircleParams::default()).unwrap();
    let id = team.team_circle_id;
    peer.join_team_circle_room_code(id, host.local_quic_addr(), &team.room_code.unwrap()).await.unwrap();
    host.ensure_team_connected(peer.device_id(), id).await.unwrap();
    let writer = host.team_runtime.team_links.write().await;
    let lookup = host.list_dispatch_teams();
    tokio::pin!(lookup);
    assert!(tokio::time::timeout(std::time::Duration::from_millis(50), &mut lookup).await.is_err());
    drop(writer);
    let roster = lookup.await.unwrap();
    assert!(roster[0].members.iter().flat_map(|m| &m.devices)
        .any(|d| d.device_id == peer.device_id() && d.online));
    host.shutdown();
    peer.shutdown();
    guest.shutdown();
}

#[tokio::test]
async fn late_cancel_does_not_hide_a_join_while_installation_is_pending() {
    let dir = tempfile::tempdir().unwrap();
    let [host, peer, guest] = revocation_fixture(&dir).await;
    let id = Uuid::now_v7();
    let prompt = TeamNearbyJoinPrompt {
        request_id: id, team_circle_id: HOST_CHOOSES, incoming: false,
        peer_device_id: host.device_id(), user_id: guest.user_identity().user_id,
        display_name: "Guest".into(), device_name: "Host".into(), platform: PlatformKind::Linux,
        verification_code: String::new(), motif_seed: String::new(),
        motif: derive_visual_verification_motif(&[0; 8]), requested_at_ms: now_unix_ms() - 60_001,
    };
    let (tx, mut rx) = oneshot::channel();
    guest.team_runtime.pending_nearby_joins.lock().unwrap().insert(
        id, PendingTeamNearbyJoin { prompt, response: Some(tx) },
    );
    // Reproduce the exact interval between winning approval and SQLite commit.
    rx.close();
    assert!(guest.respond_team_nearby_join(id, false).is_err());
    assert_eq!(guest.pending_team_nearby_joins()[0].request_id, id);
    guest.team_runtime.pending_nearby_joins.lock().unwrap().remove(&id);
    assert!(guest.pending_team_nearby_joins().is_empty());
    host.shutdown();
    peer.shutdown();
    guest.shutdown();
}

#[tokio::test]
async fn losing_admission_is_removed_even_without_a_named_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let [host, peer, guest] = revocation_fixture(&dir).await;
    let now = now_unix_ms();
    let mut winning = host.prepare_team_circle(CreateTeamCircleParams::default()).unwrap();
    let tid = winning.team_circle_id();
    winning.add_device(&host.identity, peer.user_identity(), TeamRole::Member,
        peer.build_local_team_device_entry(now), now).unwrap();
    let mut other = winning.clone();
    other.add_device(&host.identity, guest.user_identity(), TeamRole::Member,
        guest.build_local_team_device_entry(now), now).unwrap();
    guest.install_new_team(other, Some(Uuid::now_v7())).unwrap();
    assert!(guest.last_joined_team_request().is_some());
    winning.revoke_device(&host.identity, peer.device_id(), "removed", now).unwrap();
    assert!(!winning.is_revoked_device(&guest.device_id()));
    guest.apply_remote_team_epochs(tid, true, winning.snapshot().epoch_chain.clone(), None, host.device_id()).await;
    assert!(guest.team_circles.read().unwrap().get(&tid).is_none());
    assert!(guest.storage.load_team_circle_snapshot(tid).unwrap().is_none());
    assert!(guest.storage.read_config("team/last_join").unwrap().is_none());
    host.shutdown();
    peer.shutdown();
    guest.shutdown();
}

#[cfg(test)]
async fn check_live_revocation(concurrent_edit: bool) {
    let dir = tempfile::tempdir().unwrap();
    let [host, peer, guest] = revocation_fixture(&dir).await;
    let circle = host.create_team_circle(CreateTeamCircleParams::default()).unwrap();
    let tid = circle.team_circle_id;
    peer.join_team_circle_room_code(tid, host.local_quic_addr(), &circle.room_code.unwrap()).await.unwrap();
    let link = host.ensure_team_connected(peer.device_id(), tid).await.unwrap();
    let now = now_unix_ms();
    let (admission, change) = {
        let mut reg = host.team_circles.write().unwrap();
        let mgr = reg.get_mut(&tid).unwrap();
        let admission = mgr.add_device(&host.identity, guest.user_identity(), TeamRole::Member,
            guest.build_local_team_device_entry(now), now).unwrap();
        let mut policy = mgr.policy().clone();
        policy.join_policy = TeamJoinPolicy::Locked;
        (admission, mgr.update_policy(&host.identity, policy, now).unwrap())
    };
    if concurrent_edit {
        // The peer has seen the new settings but authors a profile change
        // at exactly the height of the host's revocation.
        let mut reg = peer.team_circles.write().unwrap();
        let mgr = reg.get_mut(&tid).unwrap();
        mgr.apply_remote_epoch(admission.clone()).unwrap();
        mgr.apply_remote_epoch(change).unwrap();
        mgr.update_user_profile(&peer.identity, peer.user_identity(), now).unwrap();
        assert!(mgr.is_active_device(&guest.device_id()));
    }
    host.revoke_team_access(tid, guest.user_identity().user_id, Some(guest.device_id()),
        None, Some(&admission)).await.unwrap();
    let expected = host.team_circles.read().unwrap().get(&tid).unwrap().clone();
    assert!(!expected.is_active_device(&guest.device_id()));
    assert_eq!(expected.policy().join_policy, TeamJoinPolicy::Locked);
    timeout(Duration::from_secs(5), async {
        loop {
            let actual = peer.team_circles.read().unwrap().get(&tid).unwrap().clone();
            if actual.head_hash().unwrap() == expected.head_hash().unwrap() && actual.is_key_current() {
                assert!(!actual.is_active_device(&guest.device_id()));
                assert_eq!(actual.team_secret_epoch_key(), expected.team_secret_epoch_key());
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.unwrap();
    assert!(link.close_reason().is_none());
    host.shutdown();
    peer.shutdown();
    guest.shutdown();
}

#[tokio::test]
async fn a_draft_prepared_before_profile_separation_cannot_be_persisted() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = EngineConfig::default_for(dir.path().to_owned(), "Host".into(), PlatformKind::Linux);
    cfg.bind_addr = "127.0.0.1:0".parse().unwrap();
    cfg.enable_mdns = false;
    cfg.enable_iroh = false;
    let engine = UniSyncEngine::start(cfg).await.unwrap();
    let draft = engine.prepare_team_circle(CreateTeamCircleParams::default()).unwrap();
    let tid = draft.team_circle_id();
    let solo = CircleManager::create(&engine.identity, engine.local_profile()).unwrap();
    {
        let mut guard = engine.circle.write().unwrap();
        engine.save_revoked_personal_circle(solo.snapshot()).unwrap();
        *guard = Some(solo);
    }
    assert!(engine.install_new_team(draft, None).is_err());
    assert!(engine.team_circles.read().unwrap().is_empty());
    assert!(engine.storage.load_team_circle_snapshot(tid).unwrap().is_none());
    engine.shutdown();
}

/// Review #3 regression: Cancellation (via API or persisted DB) or member revocation
/// occurring DURING redial MUST NEVER resend `TeamDispatchOffer` on the redialed link.
#[tokio::test]
async fn cancelled_offer_and_revoked_member_during_redial_are_never_resent() {
    #[derive(Clone, Copy)]
    enum MidRedialAction {
        CancelApi,
        CancelDbOnly,
        RevokeMember,
    }

    for action in [
        MidRedialAction::CancelApi,
        MidRedialAction::CancelDbOnly,
        MidRedialAction::RevokeMember,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let [host, guest, _extra] = revocation_fixture(&dir).await;
        let circle = host
            .create_team_circle(CreateTeamCircleParams::default())
            .unwrap();
        let tid = circle.team_circle_id;
        guest
            .join_team_circle_room_code(tid, host.local_quic_addr(), &circle.room_code.unwrap())
            .await
            .unwrap();

        let guest_did = guest.device_id();
        let guest_uid = guest.user_identity().user_id;
        let guest_id = guest.identity.clone();
        let guest_profile = guest.local_profile();
        let guest_circles = guest.team_circles.clone();
        let (guest_epoch, guest_head_hash) = {
            let reg = guest.team_circles.read().unwrap();
            let mgr = reg.get(&tid).unwrap();
            (mgr.current_epoch(), mgr.head_hash().unwrap())
        };
        guest.shutdown();

        // Stand up a real /unisync/team/1 QUIC endpoint using Guest's real identity & circle
        // so we can deterministically drop conn #1 on attempt 0 and pause conn #2 mid-redial.
        let mock_peer = crate::network::QuicTransport::bind_with_teams(
            "127.0.0.1:0".parse().unwrap(),
            guest_id,
            Arc::new(RwLock::new(None)),
            guest_circles,
        )
        .unwrap();
        let mock_addr = mock_peer.local_addr();

        host.team_runtime.team_links.write().await.clear();
        host.team_runtime
            .team_peer_addrs
            .lock()
            .unwrap()
            .insert((guest_did, tid), vec![mock_addr]);

        let (redial_tx, redial_rx) = oneshot::channel::<()>();
        let (release_tx, release_rx) = oneshot::channel::<()>();
        let peer_task = tokio::spawn(async move {
            let reply_hello = TeamWireMessage::TeamHello {
                protocol_version: PROTOCOL_VERSION,
                team_circle_id: tid,
                team_epoch: guest_epoch,
                head_hash: guest_head_hash,
                sender_user_id: guest_uid,
                sender_device: guest_profile,
                boot_id: Uuid::now_v7(),
            };

            // Connection #1: complete TeamHello, receive attempt-0 TeamDispatchOffer, then
            // immediately close the QUIC connection so Host hits ConnectionLost and redials.
            let inc1 = mock_peer.endpoint().accept().await.unwrap();
            let conn1 = inc1.await.unwrap();
            let (mut s1, mut r1) = conn1.accept_bi().await.unwrap();
            let _ = read_team_wire_message(&mut r1).await.unwrap();
            write_team_wire_message(&mut s1, &reply_hello).await.unwrap();
            s1.finish().unwrap();

            let (_os1, mut or1) = conn1.accept_bi().await.unwrap();
            let offer1 = read_team_wire_message(&mut or1).await.unwrap();
            assert!(matches!(
                offer1,
                Some(TeamWireMessage::TeamDispatchOffer { .. })
            ));
            conn1.close(0u32.into(), b"drop link during attempt 0");

            // Connection #2 (redial): accept TeamHello, pause mid-redial until the test
            // cancels/revokes the dispatch, then complete TeamHello and observe whether Host
            // ever resends TeamDispatchOffer on conn #2.
            let inc2 = mock_peer.endpoint().accept().await.unwrap();
            let conn2 = inc2.await.unwrap();
            let (mut s2, mut r2) = conn2.accept_bi().await.unwrap();
            let _ = read_team_wire_message(&mut r2).await.unwrap();
            let _ = redial_tx.send(());
            let _ = release_rx.await;
            let _ = write_team_wire_message(&mut s2, &reply_hello).await;
            let _ = s2.finish();

            let mut offer_resent = false;
            if let Ok(Ok((_s, mut r))) =
                timeout(Duration::from_millis(400), conn2.accept_bi()).await
            {
                if let Ok(Some(TeamWireMessage::TeamDispatchOffer { .. })) =
                    timeout(Duration::from_millis(300), read_team_wire_message(&mut r))
                        .await
                        .unwrap_or(Ok(None))
                {
                    offer_resent = true;
                }
            }
            conn2.close(0u32.into(), b"done");
            mock_peer.endpoint().close(0u32.into(), b"done");
            offer_resent
        });

        let clip = host
            .capture_manual_text(
                "REDIAL_CANCEL_GUARD_CANARY".into(),
                None,
                None,
                &ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .unwrap();
        let batch = host
            .dispatch_team_batch(TeamDispatchPlan {
                team_circle_id: tid,
                ttl_secs: 300,
                routes: vec![TeamDispatchRoute {
                    recipient_user_id: guest_uid,
                    recipient_device_ids: vec![guest_did],
                    item_ids: vec![clip.id],
                    note: None,
                    overridden_secret_item_ids: vec![],
                }],
            })
            .await
            .unwrap();
        let did = batch.device_receipts[0].dispatch_id;

        // Wait until Host has failed attempt 0 and is actively mid-redial on conn #2.
        timeout(Duration::from_secs(5), redial_rx)
            .await
            .expect("host must enter redial on conn #2")
            .unwrap();

        match action {
            MidRedialAction::CancelApi => {
                host.cancel_team_dispatch(did).await.unwrap();
            }
            MidRedialAction::CancelDbOnly => {
                assert!(host
                    .storage
                    .update_team_dispatch_status(
                        did,
                        TeamDispatchStatus::Cancelled,
                        Some("external cancel during redial"),
                        now_unix_ms(),
                    )
                    .unwrap());
            }
            MidRedialAction::RevokeMember => {
                host.revoke_team_member(
                    tid,
                    guest_uid,
                    Some(guest_did),
                    Some("revoked during redial".into()),
                )
                .await
                .unwrap();
            }
        }
        let _ = release_tx.send(());

        let offer_resent = timeout(Duration::from_secs(5), peer_task)
            .await
            .unwrap()
            .unwrap();
        assert!(
            !offer_resent,
            "cancelled or revoked offer MUST NEVER be resent after redial"
        );
        assert_eq!(
            host.storage.get_team_dispatch(did).unwrap().unwrap().status,
            TeamDispatchStatus::Cancelled
        );

        host.shutdown();
        _extra.shutdown();
    }
}

/// Review #5 regression (Part 1): `send_team_message_on_conn` propagates stream errors (never
/// discards with `let _ =`) and `broadcast_team_messages` stops sending `TeamKeyGrant` when
/// `TeamEpochUpdate` fails on a stream reset, without closing the healthy connection.
#[tokio::test]
async fn send_team_message_on_conn_propagates_stream_reset_and_stops_key_grant_sequence() {
    let dir = tempfile::tempdir().unwrap();
    let [host, peer, guest] = revocation_fixture(&dir).await;
    let circle = host
        .create_team_circle(CreateTeamCircleParams::default())
        .unwrap();
    let tid = circle.team_circle_id;
    peer.join_team_circle_room_code(tid, host.local_quic_addr(), &circle.room_code.unwrap())
        .await
        .unwrap();

    let peer_did = peer.device_id();
    let peer_uid = peer.user_identity().user_id;
    let peer_id = peer.identity.clone();
    let peer_profile = peer.local_profile();
    let peer_circles = peer.team_circles.clone();
    let (peer_epoch, peer_head_hash) = {
        let reg = peer.team_circles.read().unwrap();
        let mgr = reg.get(&tid).unwrap();
        (mgr.current_epoch(), mgr.head_hash().unwrap())
    };
    peer.shutdown();

    let mock_peer = crate::network::QuicTransport::bind_with_teams(
        "127.0.0.1:0".parse().unwrap(),
        peer_id,
        Arc::new(RwLock::new(None)),
        peer_circles,
    )
    .unwrap();
    let mock_addr = mock_peer.local_addr();
    host.team_runtime.team_links.write().await.clear();
    host.team_runtime
        .team_peer_addrs
        .lock()
        .unwrap()
        .insert((peer_did, tid), vec![mock_addr]);

    let (server_done_tx, server_done_rx) = oneshot::channel::<(usize, usize)>();
    tokio::spawn(async move {
        let reply_hello = TeamWireMessage::TeamHello {
            protocol_version: PROTOCOL_VERSION,
            team_circle_id: tid,
            team_epoch: peer_epoch,
            head_hash: peer_head_hash,
            sender_user_id: peer_uid,
            sender_device: peer_profile,
            boot_id: Uuid::now_v7(),
        };
        let inc = mock_peer.endpoint().accept().await.unwrap();
        let conn = inc.await.unwrap();
        let (mut hs_s, mut hs_r) = conn.accept_bi().await.unwrap();
        let _ = read_team_wire_message(&mut hs_r).await.unwrap();
        write_team_wire_message(&mut hs_s, &reply_hello)
            .await
            .unwrap();
        hs_s.finish().unwrap();

        let mut epoch_updates_seen = 0usize;
        let mut key_grants_seen = 0usize;
        while let Ok(Ok((mut s, mut r))) =
            timeout(Duration::from_millis(500), conn.accept_bi()).await
        {
            if let Ok(Some(msg)) = read_team_wire_message(&mut r).await {
                match msg {
                    TeamWireMessage::TeamEpochUpdate(_) => {
                        epoch_updates_seen += 1;
                        // Reset ONLY this stream without closing the QUIC connection.
                        let _ = s.reset(7u32.into());
                    }
                    TeamWireMessage::TeamKeyGrant(_) => {
                        key_grants_seen += 1;
                        let _ = s.finish();
                    }
                    _ => {
                        let _ = s.finish();
                    }
                }
            }
        }
        let _ = server_done_tx.send((epoch_updates_seen, key_grants_seen));
        mock_peer.endpoint().close(0u32.into(), b"done");
    });

    let conn = host.ensure_team_connected(peer_did, tid).await.unwrap();
    let (ep_msg, grant_msg) = {
        let reg = host.team_circles.read().unwrap();
        let mgr = reg.get(&tid).unwrap();
        (
            TeamWireMessage::TeamEpochUpdate(mgr.snapshot().latest_epoch.clone()),
            TeamWireMessage::TeamKeyGrant(mgr.current_key_grant().unwrap().unwrap()),
        )
    };

    // Direct call MUST propagate stream reset as Err instead of swallowing it.
    let direct_err = send_team_message_on_conn(&conn, &ep_msg).await;
    assert!(
        direct_err.is_err(),
        "send_team_message_on_conn must propagate stream reset errors"
    );
    assert!(
        conn.close_reason().is_none(),
        "per-stream reset must leave shared QUIC connection alive"
    );

    // Ordered broadcast [TeamEpochUpdate, TeamKeyGrant] MUST abort after TeamEpochUpdate fails.
    host.broadcast_team_messages(vec![peer_did], tid, vec![ep_msg, grant_msg])
        .await;
    let (epochs_seen, grants_seen) = timeout(Duration::from_secs(5), server_done_rx)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(epochs_seen, 2);
    assert_eq!(
        grants_seen, 0,
        "TeamKeyGrant must NOT be sent blindly after TeamEpochUpdate stream failed"
    );
    assert!(conn.close_reason().is_none());

    host.shutdown();
    guest.shutdown();
}

/// Review #5 regression (Part 2): When a `TeamKeyGrant` arrives out-of-order / rejected due to
/// epoch mismatch (even when the peer's older local epoch key was current!), the receiver triggers
/// explicit `request_team_epoch_sync_on` and retries cleanly — including when `TeamEpochSyncResponse`
/// delivers the missing rotation epoch without carrying `key_grant`.
#[tokio::test]
async fn out_of_order_key_grant_triggers_epoch_resync_and_retries_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let [host, peer, guest] = revocation_fixture(&dir).await;
    let circle = host
        .create_team_circle(CreateTeamCircleParams::default())
        .unwrap();
    let tid = circle.team_circle_id;
    let room_code = circle.room_code.unwrap();
    peer.join_team_circle_room_code(tid, host.local_quic_addr(), &room_code)
        .await
        .unwrap();
    guest
        .join_team_circle_room_code(tid, host.local_quic_addr(), &room_code)
        .await
        .unwrap();

    // Ensure Peer has observed Guest's admission and holds a live link to Host.
    host.ensure_team_connected(peer.device_id(), tid)
        .await
        .unwrap();
    timeout(Duration::from_secs(5), async {
        loop {
            if peer
                .team_circles
                .read()
                .unwrap()
                .get(&tid)
                .is_some_and(|m| m.is_active_device(&guest.device_id()) && m.is_key_current())
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();

    // Part A: Host revokes Guest locally (producing Epoch N+1 + rotated Key K1) WITHOUT pushing
    // TeamEpochUpdate to Peer. Send ONLY TeamKeyGrant over the live link -> Peer must detect the
    // rejected grant even though its older epoch's key was current, resync via
    // request_team_epoch_sync_on, and install K1!
    let (rev_epoch, key_grant, expected_head, expected_key) = {
        let mut reg = host.team_circles.write().unwrap();
        let mgr = reg.get_mut(&tid).unwrap();
        let outcome = mgr
            .revoke_device(&host.identity, guest.device_id(), "rotated", now_unix_ms())
            .unwrap();
        host.storage
            .save_team_circle_snapshot(mgr.snapshot(), TeamRole::Host)
            .unwrap();
        (
            outcome.epoch,
            outcome.key_grant,
            mgr.head_hash().unwrap(),
            *mgr.team_secret_epoch_key(),
        )
    };
    // Confirm Peer is still on the older epoch with `is_key_current() == true`!
    {
        let reg = peer.team_circles.read().unwrap();
        let mgr = reg.get(&tid).unwrap();
        assert!(mgr.is_key_current());
        assert!(mgr.is_active_device(&guest.device_id()));
    }

    host.send_team_message_to_peer(
        peer.device_id(),
        tid,
        &TeamWireMessage::TeamKeyGrant(key_grant.clone()),
    )
    .await
    .unwrap();

    timeout(Duration::from_secs(5), async {
        loop {
            let actual = peer.team_circles.read().unwrap().get(&tid).unwrap().clone();
            if actual.head_hash().unwrap() == expected_head && actual.is_key_current() {
                assert!(!actual.is_active_device(&guest.device_id()));
                assert_eq!(*actual.team_secret_epoch_key(), expected_key);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("Peer must resync epochs and adopt rotated key after out-of-order TeamKeyGrant");

    // Part B: Verify explicit post-sync retry when `TeamEpochSyncResponse` returns the missing
    // rotation epoch with `key_grant: None`!
    let (epoch2, grant2, expected_head2, expected_key2) = {
        let mut reg = host.team_circles.write().unwrap();
        let mgr = reg.get_mut(&tid).unwrap();
        let (epoch2, grant2) = mgr
            .rotate_key(&host.identity, "manual rotation", now_unix_ms())
            .unwrap();
        host.storage
            .save_team_circle_snapshot(mgr.snapshot(), TeamRole::Host)
            .unwrap();
        (
            epoch2,
            grant2,
            mgr.head_hash().unwrap(),
            *mgr.team_secret_epoch_key(),
        )
    };
    let host_id = host.identity.clone();
    let host_uid = host.user_identity().user_id;
    let host_profile = host.local_profile();
    let host_circles = host.team_circles.clone();
    let peer_addr = peer.local_quic_addr();
    let peer_pub = peer.identity.ed25519_public_bytes();
    let old_epoch_num = rev_epoch.body.epoch;
    let old_head_hash = rev_epoch.epoch_hash().unwrap();

    // Connect to Peer with Host's identity advertising the OLD epoch in TeamHello (so TeamHello
    // does NOT trigger sync), push ONLY TeamKeyGrant(grant2), and answer Peer's
    // TeamEpochSyncRequest with `epochs: vec![epoch2], key_grant: None`!
    let sender_transport = crate::network::QuicTransport::bind_with_teams(
        "127.0.0.1:0".parse().unwrap(),
        host_id,
        Arc::new(RwLock::new(None)),
        host_circles,
    )
    .unwrap();
    let conn = sender_transport
        .connect_team_peer(peer_addr, tid, peer_pub)
        .await
        .unwrap();
    let (mut hs_s, mut hs_r) = conn.open_bi().await.unwrap();
    write_team_wire_message(
        &mut hs_s,
        &TeamWireMessage::TeamHello {
            protocol_version: PROTOCOL_VERSION,
            team_circle_id: tid,
            team_epoch: old_epoch_num,
            head_hash: old_head_hash,
            sender_user_id: host_uid,
            sender_device: host_profile,
            boot_id: Uuid::now_v7(),
        },
    )
    .await
    .unwrap();
    hs_s.finish().unwrap();
    let _ = read_team_wire_message(&mut hs_r).await.unwrap();

    let sync_responder = {
        let conn = conn.clone();
        let epoch2 = epoch2.clone();
        tokio::spawn(async move {
            let (mut s, mut r) = timeout(Duration::from_secs(5), conn.accept_bi())
                .await
                .expect("Peer must issue TeamEpochSyncRequest after rejected TeamKeyGrant")
                .unwrap();
            let req = read_team_wire_message(&mut r).await.unwrap();
            assert!(matches!(
                req,
                Some(TeamWireMessage::TeamEpochSyncRequest { team_circle_id, .. })
                    if team_circle_id == tid
            ));
            write_team_wire_message(
                &mut s,
                &TeamWireMessage::TeamEpochSyncResponse {
                    team_circle_id: tid,
                    full_chain: false,
                    epochs: vec![epoch2],
                    key_grant: None, // Forces Peer to retry the originally rejected grant!
                },
            )
            .await
            .unwrap();
            s.finish().unwrap();
        })
    };

    send_team_message_on_conn(&conn, &TeamWireMessage::TeamKeyGrant(grant2))
        .await
        .unwrap();
    sync_responder.await.unwrap();

    timeout(Duration::from_secs(5), async {
        loop {
            let actual = peer.team_circles.read().unwrap().get(&tid).unwrap().clone();
            if actual.head_hash().unwrap() == expected_head2 && actual.is_key_current() {
                assert_eq!(*actual.team_secret_epoch_key(), expected_key2);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("Peer must retry and install rotated key after epoch sync returned key_grant: None");

    conn.close(0u32.into(), b"done");
    sender_transport.endpoint().close(0u32.into(), b"done");
    host.shutdown();
    peer.shutdown();
    guest.shutdown();
}

/// Review #8 regression: A failed/cancelled offer stream on a shared Team QUIC connection
/// MUST NEVER close or evict the healthy connection or terminate an unrelated concurrent transfer.
#[tokio::test]
async fn failed_offer_stream_does_not_kill_concurrent_transfer_on_shared_connection() {
    let dir = tempfile::tempdir().unwrap();
    let [host, peer, _guest] = revocation_fixture(&dir).await;
    let circle = host
        .create_team_circle(CreateTeamCircleParams::default())
        .unwrap();
    let tid = circle.team_circle_id;
    peer.join_team_circle_room_code(tid, host.local_quic_addr(), &circle.room_code.unwrap())
        .await
        .unwrap();
    peer.set_team_auto_accept_policy(tid, TeamAutoAcceptPolicy::AutoAcceptAll)
        .unwrap();

    let peer_did = peer.device_id();
    let peer_uid = peer.user_identity().user_id;
    let shared_conn = host.ensure_team_connected(peer_did, tid).await.unwrap();
    let orig_stable_id = shared_conn.stable_id();

    // Part 1: A per-stream offer failure (empty items -> Peer closes that stream cleanly without
    // sending ACK) MUST classify as StreamFailed, MUST NOT close `shared_conn`, and `evict_team_link`
    // MUST refuse to evict or close a healthy link.
    let bad_offer = TeamWireMessage::TeamDispatchOffer {
        team_circle_id: tid,
        dispatch_id: DispatchId::new(),
        sender_user_id: host.user_identity().user_id,
        sender_user_name: host.user_identity().display_name,
        sender_device_id: host.device_id(),
        sender_device_name: host.local_profile().device_name,
        items: vec![],
        total_bytes: 0,
        note: None,
        expires_at_ms: None,
        created_at_ms: now_unix_ms(),
    };
    let attempt_err = send_team_offer_attempt(&shared_conn, &bad_offer).await;
    assert!(matches!(
        attempt_err,
        Err(TeamOfferAttemptError::StreamFailed(_))
    ));
    assert!(
        shared_conn.close_reason().is_none(),
        "per-stream offer failure must never close the shared QUIC connection"
    );
    host.evict_team_link(peer_did, tid, orig_stable_id).await;
    assert_eq!(
        host.team_runtime
            .team_links
            .read()
            .await
            .get(&(peer_did, tid))
            .map(|l| l.conn.stable_id()),
        Some(orig_stable_id),
        "evict_team_link must never evict or close a healthy shared QUIC connection"
    );

    // Part 2: Start an active 2 MiB binary file transfer (Transfer A) on `shared_conn` while
    // concurrently sending multiple failing offer streams AND a cancelled offer on the EXACT SAME
    // shared QUIC connection. Transfer A must finish with 100% BLAKE3 verification on `shared_conn`!
    let big_path = dir.path().join("concurrent_transfer_2mb.bin");
    let big_bytes: Vec<u8> = (0..(2 * 1024 * 1024))
        .map(|i| ((i * 29 + 13) % 251) as u8)
        .collect();
    let big_hash = *blake3::hash(&big_bytes).as_bytes();
    std::fs::write(&big_path, &big_bytes).unwrap();
    let staged_big = host.stage_team_file(big_path).await.unwrap().unwrap();

    let batch_a = host
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 300,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: peer_uid,
                recipient_device_ids: vec![peer_did],
                item_ids: vec![staged_big.id],
                note: Some("Transfer A".into()),
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();
    let did_a = batch_a.device_receipts[0].dispatch_id;

    // Concurrently fire failing offer streams + a cancelled offer over the SAME shared connection!
    for _ in 0..3 {
        let mut failing = bad_offer.clone();
        if let TeamWireMessage::TeamDispatchOffer { dispatch_id, .. } = &mut failing {
            *dispatch_id = DispatchId::new();
        }
        assert!(matches!(
            send_team_offer_attempt(&shared_conn, &failing).await,
            Err(TeamOfferAttemptError::StreamFailed(_))
        ));
    }

    // Wait for Transfer A to complete cleanly on the exact same shared connection!
    timeout(Duration::from_secs(10), async {
        loop {
            if host
                .storage
                .get_team_dispatch(did_a)
                .unwrap()
                .is_some_and(|r| r.status == TeamDispatchStatus::AcceptedVerified)
                && peer
                    .get_team_inbox_blob(&big_hash)
                    .unwrap()
                    .is_some_and(|b| b.len() == big_bytes.len() && *blake3::hash(&b).as_bytes() == big_hash)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("concurrent Transfer A must complete cleanly despite failing offer streams");

    assert!(
        shared_conn.close_reason().is_none(),
        "shared QUIC connection must remain open after Transfer A and failing offer streams"
    );
    assert_eq!(
        host.team_runtime
            .team_links
            .read()
            .await
            .get(&(peer_did, tid))
            .map(|l| l.conn.stable_id()),
        Some(orig_stable_id)
    );

    host.shutdown();
    peer.shutdown();
    _guest.shutdown();
}

/// PRO-124 Item 1 defensive duplicate-offer fallback: even if `pending_incoming_offers`
/// is empty in memory when a duplicate `TeamDispatchOffer` hits a SQLite `PRIMARY KEY`
/// collision against an unexpired `AwaitingConsent` row with matching items, the receiver
/// MUST re-populate `pending_incoming_offers` from persisted items and reply
/// `TeamDispatchOfferAck` instead of `TeamDispatchCancel`.
#[tokio::test]
async fn duplicate_offer_pk_collision_repopulates_pending_offers_and_reacks() {
    let dir = tempfile::tempdir().unwrap();
    let [host, guest, _extra] = revocation_fixture(&dir).await;
    let circle = host
        .create_team_circle(CreateTeamCircleParams::default())
        .unwrap();
    let tid = circle.team_circle_id;
    guest
        .join_team_circle_room_code(tid, host.local_quic_addr(), &circle.room_code.unwrap())
        .await
        .unwrap();

    let clip = host
        .capture_manual_text(
            "defensive fallback canary for this test".into(),
            None,
            None,
            &ClipboardProbe::default(),
        )
        .await
        .unwrap()
        .unwrap();
    let batch = host
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 300,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: guest.user_identity().user_id,
                recipient_device_ids: vec![guest.device_id()],
                item_ids: vec![clip.id],
                note: Some("defensive fallback".into()),
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();
    let did = batch.device_receipts[0].dispatch_id;

    timeout(Duration::from_secs(5), async {
        loop {
            if guest
                .list_pending_team_offers()
                .iter()
                .any(|o| o.dispatch_id == did)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();

    // Wipe in-memory `pending_incoming_offers` while keeping persisted SQLite `AwaitingConsent` + items.
    guest
        .team_runtime
        .pending_incoming_offers
        .lock()
        .unwrap()
        .clear();
    assert!(guest.list_pending_team_offers().is_empty());

    // Build exact duplicate `TeamDispatchOffer` from Host's persisted ledger and resend on live link.
    let row = host.storage.get_team_dispatch(did).unwrap().unwrap();
    let items: Vec<TeamOfferItemSummary> = host
        .storage
        .list_dispatch_items(did)
        .unwrap()
        .into_iter()
        .map(|i| i.summary)
        .collect();
    let dup_offer = TeamWireMessage::TeamDispatchOffer {
        team_circle_id: tid,
        dispatch_id: did,
        sender_user_id: row.sender_user_id,
        sender_user_name: row.sender_user_name,
        sender_device_id: row.sender_device_id,
        sender_device_name: row.sender_device_name,
        items,
        total_bytes: row.total_bytes,
        note: row.note,
        expires_at_ms: row.expires_at_ms,
        created_at_ms: row.created_at_ms,
    };
    let conn = host.ensure_team_connected(guest.device_id(), tid).await.unwrap();
    // A different dispatch arrives on two independently scheduled streams.
    // Deliver the closure first, then let the delayed offer reach registration.
    let early_id = DispatchId(Uuid::now_v7());
    let close = TeamWireMessage::TeamDispatchCancel { dispatch_id: early_id, reason: None };
    send_team_message_on_conn(&conn, &close).await.unwrap();
    let mut late = dup_offer.clone();
    if let TeamWireMessage::TeamDispatchOffer { dispatch_id, .. } = &mut late {
        *dispatch_id = early_id;
    }
    assert!(matches!(send_team_offer_attempt(&conn, &late).await.unwrap(),
        TeamWireMessage::TeamDispatchCancel { dispatch_id, .. } if dispatch_id == early_id));
    assert!(guest.storage.get_team_dispatch(early_id).unwrap().is_none());
    assert!(guest.list_pending_team_offers().is_empty());
    let reply = send_team_offer_attempt(&conn, &dup_offer)
        .await
        .expect("duplicate matching offer must receive reply");
    assert!(
        matches!(
            reply,
            TeamWireMessage::TeamDispatchOfferAck { dispatch_id, .. } if dispatch_id == did
        ),
        "defensive fallback must re-ACK instead of cancelling"
    );

    // `pending_incoming_offers` must now be re-populated from persisted items and accept cleanly!
    assert_eq!(guest.list_pending_team_offers().len(), 1);
    assert_eq!(guest.list_pending_team_offers()[0].dispatch_id, did);
    let mut arrivals = guest.subscribe_urgent();
    let (reply, result) = tokio::join!(
        send_team_offer_attempt(&conn, &dup_offer),
        guest.respond_team_offer(did, TeamOfferAction::AcceptAll, None, false),
    );
    result.unwrap();
    // The duplicate can race completion of manual consent. Neither a pending
    // re-ACK nor a terminal rejection may resurrect a prompt.
    assert!(matches!(
        reply.unwrap(),
        TeamWireMessage::TeamDispatchOfferAck { .. } | TeamWireMessage::TeamDispatchCancel { .. }
    ));
    assert!(guest.list_pending_team_offers().is_empty());
    assert!(guest
        .respond_team_offer(did, TeamOfferAction::Decline, None, false)
        .await
        .is_err());
    while let Ok(ev) = arrivals.try_recv() {
        assert!(!matches!(ev, EngineEvent::TeamOfferArrived(o) if o.dispatch_id == did));
    }
    timeout(Duration::from_secs(5), async {
        loop {
            if host
                .storage
                .get_team_dispatch(did)
                .unwrap()
                .is_some_and(|r| r.status == TeamDispatchStatus::AcceptedVerified)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();

    host.shutdown();
    guest.shutdown();
    _extra.shutdown();
}

/// Verifier-caught concurrency regression (Windows A, B, and C):
/// 1. After `!offer_acked` transitions an outgoing dispatch to `QueuedOffline` while retaining
///    `outgoing_dispatches`, `consent_tx` MUST be cleared and even a stale/closed `consent_tx`
///    MUST NOT drop an incoming `TeamDispatchResponse`.
/// 2. If `TeamDispatchResponse` arrives WHILE the offer stream is still open (`tx.send()` lands
///    inside `consent_rx`) and the offer stream then fails (`!offer_acked`), Host MUST drain
///    `consent_rx` and complete the transfer to `AcceptedVerified` instead of dropping the decision.
#[tokio::test]
async fn team_dispatch_response_after_lost_ack_is_never_dropped_by_stale_consent_tx() {
    let dir = tempfile::tempdir().unwrap();
    let [host, guest, _extra] = revocation_fixture(&dir).await;
    let circle = host
        .create_team_circle(CreateTeamCircleParams::default())
        .unwrap();
    let tid = circle.team_circle_id;
    guest
        .join_team_circle_room_code(tid, host.local_quic_addr(), &circle.room_code.unwrap())
        .await
        .unwrap();

    let guest_did = guest.device_id();
    let guest_uid = guest.user_identity().user_id;
    let guest_real_addr = guest.local_quic_addr();
    let (guest_epoch, guest_head_hash) = {
        let reg = guest.team_circles.read().unwrap();
        let mgr = reg.get(&tid).unwrap();
        (mgr.current_epoch(), mgr.head_hash().unwrap())
    };

    // Stand up a real /unisync/team/1 proxy endpoint using Guest's identity so we can
    // deterministically drop/reset offer ACKs while real `guest` still accepts the offer.
    let mock_peer = crate::network::QuicTransport::bind_with_teams(
        "127.0.0.1:0".parse().unwrap(),
        guest.identity.clone(),
        Arc::new(RwLock::new(None)),
        guest.team_circles.clone(),
    )
    .unwrap();
    let mock_addr = mock_peer.local_addr();

    // ── Subtest A (Windows A & C): `!offer_acked` -> `QueuedOffline` -> `TeamDispatchResponse` ──
    host.team_runtime.team_links.write().await.clear();
    host.team_runtime
        .team_peer_addrs
        .lock()
        .unwrap()
        .insert((guest_did, tid), vec![mock_addr]);

    let (offer1_tx, offer1_rx) = oneshot::channel::<TeamWireMessage>();
    let reply_hello_a = TeamWireMessage::TeamHello {
        protocol_version: PROTOCOL_VERSION,
        team_circle_id: tid,
        team_epoch: guest_epoch,
        head_hash: guest_head_hash,
        sender_user_id: guest_uid,
        sender_device: guest.local_profile(),
        boot_id: Uuid::now_v7(),
    };
    let mock_ep_a = mock_peer.endpoint().clone();
    let proxy_a = tokio::spawn(async move {
        let inc = mock_ep_a.accept().await.unwrap();
        let conn = inc.await.unwrap();
        let (mut hs_s, mut hs_r) = conn.accept_bi().await.unwrap();
        let _ = read_team_wire_message(&mut hs_r).await.unwrap();
        write_team_wire_message(&mut hs_s, &reply_hello_a)
            .await
            .unwrap();
        hs_s.finish().unwrap();

        let (mut os, mut or) = conn.accept_bi().await.unwrap();
        let offer = read_team_wire_message(&mut or).await.unwrap().unwrap();
        let _ = offer1_tx.send(offer);
        // Reset ONLY this offer stream without ACK (`StreamFailed` -> `!offer_acked` -> QueuedOffline).
        let _ = os.reset(1u32.into());
        tokio::time::sleep(Duration::from_millis(100)).await;
        conn.close(0u32.into(), b"proxy a done");
    });

    let clip_a = host
        .capture_manual_text(
            "WINDOW_A_STALE_CONSENT_TX_CANARY".into(),
            None,
            None,
            &ClipboardProbe::default(),
        )
        .await
        .unwrap()
        .unwrap();
    let batch_a = host
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 300,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: guest_uid,
                recipient_device_ids: vec![guest_did],
                item_ids: vec![clip_a.id],
                note: Some("window A".into()),
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();
    let did_a = batch_a.device_receipts[0].dispatch_id;

    let captured_offer_a = timeout(Duration::from_secs(5), offer1_rx)
        .await
        .unwrap()
        .unwrap();
    proxy_a.await.unwrap();

    // Wait for Host's runner to exit `!offer_acked` into `QueuedOffline` while retaining `outgoing_dispatches`.
    timeout(Duration::from_secs(5), async {
        loop {
            let queued = host
                .storage
                .get_team_dispatch(did_a)
                .unwrap()
                .is_some_and(|r| r.status == TeamDispatchStatus::QueuedOffline);
            let idle = !host
                .team_runtime
                .inflight_outgoing_dispatches
                .lock()
                .unwrap()
                .contains(&did_a);
            if queued && idle {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();

    // Verify Window A cleanup: `outgoing_dispatches` still holds `did_a` with `consent_tx == None`.
    {
        let mut out = host.team_runtime.outgoing_dispatches.lock().unwrap();
        let st = out
            .get_mut(&did_a)
            .expect("outgoing_dispatches must retain queued dispatch");
        assert!(
            st.consent_tx.is_none(),
            "failed offer attempt must clear consent_tx instead of leaving a dead sender"
        );
        // Also verify defensive Window A/C fallback: inject an already-closed Sender into `consent_tx`
        // and prove `TeamDispatchResponse` STILL resumes instead of silently dropping it!
        let (closed_tx, closed_rx) = oneshot::channel();
        drop(closed_rx);
        st.consent_tx = Some(closed_tx);
    }

    // Restore Host's peer address to real `guest`, deliver the captured offer to real `guest`,
    // and have real `guest` accept and send `TeamDispatchResponse` to Host!
    host.team_runtime.team_links.write().await.clear();
    host.team_runtime
        .team_peer_addrs
        .lock()
        .unwrap()
        .insert((guest_did, tid), vec![guest_real_addr]);
    let real_conn = host.ensure_team_connected(guest_did, tid).await.unwrap();
    let ack = send_team_offer_attempt(&real_conn, &captured_offer_a)
        .await
        .unwrap();
    assert!(matches!(
        ack,
        TeamWireMessage::TeamDispatchOfferAck { dispatch_id, .. } if dispatch_id == did_a
    ));

    guest
        .respond_team_offer(did_a, TeamOfferAction::AcceptAll, None, false)
        .await
        .unwrap();

    timeout(Duration::from_secs(5), async {
        loop {
            if host
                .storage
                .get_team_dispatch(did_a)
                .unwrap()
                .is_some_and(|r| r.status == TeamDispatchStatus::AcceptedVerified)
                && guest
                    .storage
                    .get_team_dispatch(did_a)
                    .unwrap()
                    .is_some_and(|r| r.status == TeamDispatchStatus::AcceptedVerified)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("TeamDispatchResponse arriving after !offer_acked must never be dropped");

    // ── Subtest B (Window B): `TeamDispatchResponse` arrives WHILE offer stream is open,
    //    landing inside `consent_rx`, and THEN offer stream fails (`!offer_acked`)! ──
    host.team_runtime.team_links.write().await.clear();
    host.team_runtime
        .team_peer_addrs
        .lock()
        .unwrap()
        .insert((guest_did, tid), vec![mock_addr]);

    let (offer2_tx, offer2_rx) = oneshot::channel::<TeamWireMessage>();
    let (reset_offer2_tx, reset_offer2_rx) = oneshot::channel::<()>();
    let reply_hello_b = TeamWireMessage::TeamHello {
        protocol_version: PROTOCOL_VERSION,
        team_circle_id: tid,
        team_epoch: guest_epoch,
        head_hash: guest_head_hash,
        sender_user_id: guest_uid,
        sender_device: guest.local_profile(),
        boot_id: Uuid::now_v7(),
    };
    let mock_ep_b = mock_peer.endpoint().clone();
    let proxy_b = tokio::spawn(async move {
        let inc = mock_ep_b.accept().await.unwrap();
        let conn = inc.await.unwrap();
        let (mut hs_s, mut hs_r) = conn.accept_bi().await.unwrap();
        let _ = read_team_wire_message(&mut hs_r).await.unwrap();
        write_team_wire_message(&mut hs_s, &reply_hello_b)
            .await
            .unwrap();
        hs_s.finish().unwrap();

        let (mut os, mut or) = conn.accept_bi().await.unwrap();
        let offer = read_team_wire_message(&mut or).await.unwrap().unwrap();
        let _ = offer2_tx.send(offer);
        // Hold the offer stream open (no ACK yet!) until Guest has delivered TeamDispatchResponse
        // straight into Host's `consent_rx`, then fail the offer stream!
        let _ = reset_offer2_rx.await;
        let _ = os.reset(2u32.into());
        tokio::time::sleep(Duration::from_millis(50)).await;
        conn.close(0u32.into(), b"proxy b done");
    });

    let clip_b = host
        .capture_manual_text(
            "WINDOW_B_INFLIGHT_CONSENT_RX_CANARY".into(),
            None,
            None,
            &ClipboardProbe::default(),
        )
        .await
        .unwrap()
        .unwrap();
    let batch_b = host
        .dispatch_team_batch(TeamDispatchPlan {
            team_circle_id: tid,
            ttl_secs: 300,
            routes: vec![TeamDispatchRoute {
                recipient_user_id: guest_uid,
                recipient_device_ids: vec![guest_did],
                item_ids: vec![clip_b.id],
                note: Some("window B".into()),
                overridden_secret_item_ids: vec![],
            }],
        })
        .await
        .unwrap();
    let did_b = batch_b.device_receipts[0].dispatch_id;

    let captured_offer_b = timeout(Duration::from_secs(5), offer2_rx)
        .await
        .unwrap()
        .unwrap();

    // While Host's offer stream to `mock_peer` is STILL open and awaiting ACK:
    // restore Host's peer address to real `guest`, deliver offer B to real `guest`, and have
    // real `guest` accept -> sends `TeamDispatchResponse` directly into Host's live `consent_rx`!
    host.team_runtime.team_links.write().await.clear();
    host.team_runtime
        .team_peer_addrs
        .lock()
        .unwrap()
        .insert((guest_did, tid), vec![guest_real_addr]);
    let real_conn_b = host.ensure_team_connected(guest_did, tid).await.unwrap();
    let ack_b = send_team_offer_attempt(&real_conn_b, &captured_offer_b)
        .await
        .unwrap();
    assert!(matches!(
        ack_b,
        TeamWireMessage::TeamDispatchOfferAck { dispatch_id, .. } if dispatch_id == did_b
    ));

    guest
        .respond_team_offer(did_b, TeamOfferAction::AcceptAll, None, false)
        .await
        .unwrap();
    // Wait until Host has consumed `consent_tx` (proving decision is buffered inside `consent_rx`!).
    timeout(Duration::from_secs(5), async {
        loop {
            let consumed = host
                .team_runtime
                .outgoing_dispatches
                .lock()
                .unwrap()
                .get(&did_b)
                .is_some_and(|st| st.consent_tx.is_none());
            if consumed {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    // Now fail the open offer stream (`!offer_acked`)! Host must recover the buffered decision
    // from `consent_rx` and complete the transfer to real `guest`!
    let _ = reset_offer2_tx.send(());
    proxy_b.await.unwrap();

    timeout(Duration::from_secs(5), async {
        loop {
            if host
                .storage
                .get_team_dispatch(did_b)
                .unwrap()
                .is_some_and(|r| r.status == TeamDispatchStatus::AcceptedVerified)
                && guest
                    .storage
                    .get_team_dispatch(did_b)
                    .unwrap()
                    .is_some_and(|r| r.status == TeamDispatchStatus::AcceptedVerified)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("decision already buffered in consent_rx must not be dropped when offer stream fails");

    mock_peer.endpoint().close(0u32.into(), b"done");
    host.shutdown();
    guest.shutdown();
    _extra.shutdown();
}
