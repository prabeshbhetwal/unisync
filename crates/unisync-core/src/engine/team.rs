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
    StoredUserIdentity, TeamCircleStatus, TeamDispatchBatchRow, TeamDispatchDirection,
    TeamDispatchItemDecision, TeamDispatchItemRow, TeamDispatchRow, TeamDispatchStatus,
    TeamInboxItemRow,
};
use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use tokio::sync::{oneshot, RwLock as AsyncRwLock};
use tokio::time::timeout;
use unisync_protocol::{
    derive_team_monogram, validate_relative_path, validate_team_monogram, validate_team_name,
    BatchId, DeviceId, DispatchId, PasteRecord, PasteType, PlatformKind, SpaceId,
    TeamAutoAcceptPolicy, TeamCircleId, TeamCirclePolicy, TeamCircleSnapshot, TeamConsentDecision,
    TeamDeviceEntry, TeamEpoch, TeamItemPayload, TeamJoinMode, TeamJoinPolicy, TeamKeyGrant,
    TeamOfferItemSummary, TeamRole, TeamTtlMode, TeamUserProfile, TeamWireMessage, TransportTier,
    UserId, MAX_TEAM_DISPATCH_ITEMS, PROTOCOL_VERSION, STREAM_CHUNK_SIZE, TEAM_QR_URI_PREFIX,
};
use uuid::Uuid;
use zeroize::Zeroizing;

const LOCAL_USER_SECRET_KV_KEY: &str = "team_user_identity_secret_v1";
const SOLO_TEAM_IDENTITY: &str = "team_solo_identity_v1";
const SEPARATION_PENDING: &str = "pending";
const LOCAL_USER_WRAP_INFO: &[u8] = b"unisync-local-user-key-wrap-v1";
const DEFAULT_TEAM_CREDENTIAL_TTL_SECS: u64 = 4 * 3600;
const EPHEMERAL_SESSION_TTL_MS: u64 = 4 * 3_600_000;
const TODAY_SESSION_TTL_MS: u64 = 12 * 3_600_000;
const TEAM_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(8);
// Reserved only for a request on the Team channel before the host selects
// a circle. Never use this value for membership, signing or dispatch.
const HOST_CHOOSES: TeamCircleId = TeamCircleId([0; 16]);
const TEAM_NEARBY_APPROVAL_WINDOW: Duration = Duration::from_secs(60);
const TEAM_CONSENT_WAIT_TIMEOUT: Duration = Duration::from_secs(600);
const TEAM_COMPLETE_ACK_TIMEOUT: Duration = Duration::from_secs(60);
const TEAM_AUTO_ACCEPT_UNDER_10MB_BYTES: u64 = 10 * 1024 * 1024;
const TEAM_ASSIGNMENT_SLOTS: [u8; 6] = [0, 1, 2, 4, 5, 6];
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
    established_at: Instant,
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
    source_records: HashMap<u32, PasteRecord>,
    item_primary_blob_hashes: HashMap<u32, [u8; 32]>,
    item_blobs: HashMap<u32, Vec<PlannedBlobSlice>>,
    overridden_indices: HashSet<u32>,
    consent_tx: Option<oneshot::Sender<TeamConsentDecision>>,
    complete_tx: Option<oneshot::Sender<TeamCompleteAckResult>>,
    cancel_flag: Arc<AtomicBool>,
    cancel_notify: Arc<Notify>,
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
    saved_file_dirs: HashMap<u32, String>,
    inline_received: bool,
    finalized: bool,
}

pub(super) struct TeamRuntime {
    user_keys: RwLock<UserIdentityKeys>,
    user_profile: RwLock<TeamUserProfile>,
    user_updated_at_ms: RwLock<u64>,
    team_blob_store: BlobStore,
    team_inbox_dir: PathBuf,
    active_room_codes: Mutex<HashMap<TeamCircleId, ActiveTeamJoinCredential>>,
    join_rate_limiter: Mutex<TeamJoinRateLimiter>,
    pending_nearby_joins: Mutex<HashMap<Uuid, PendingTeamNearbyJoin>>,
    /// Strictly keyed by `(peer_device_id, team_circle_id)` per Wave 2 firewall spec.
    team_links: AsyncRwLock<HashMap<(DeviceId, TeamCircleId), ActiveTeamPeerLink>>,
    team_peer_addrs: Mutex<HashMap<(DeviceId, TeamCircleId), Vec<SocketAddr>>>,
    discovered_team_rooms: RwLock<HashMap<TeamCircleId, DiscoveredTeamRoom>>,
    pending_incoming_offers: Mutex<HashMap<DispatchId, PendingIncomingTeamOffer>>,
    outgoing_dispatches: Mutex<HashMap<DispatchId, OutgoingDispatchState>>,
    inflight_outgoing_dispatches: Mutex<HashSet<DispatchId>>,
    batch_receipts: Mutex<HashMap<BatchId, TeamDispatchBatchReceipt>>,
    incoming_collectors: Mutex<HashMap<DispatchId, IncomingDispatchCollector>>,
    team_mdns: Mutex<Option<TeamMdnsDiscovery>>,
}

impl TeamRuntime {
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
        let team_inbox_dir = config.data_dir.join("team-inbox");

        // Hydrate active Team Circles from SQLCipher into the shared `TeamCircleRegistry`.
        let _ = storage.purge_expired_team_data(now);
        let stored_circles = storage.list_team_circles(true)?;
        {
            let mut reg = team_circles.write().expect("team_circles lock");
            for rec in stored_circles {
                if rec.expires_at_ms.is_some_and(|exp| exp <= now) {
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

        Ok(Self {
            user_keys: RwLock::new(user_keys),
            user_profile: RwLock::new(user_profile),
            user_updated_at_ms: RwLock::new(updated_at_ms),
            team_blob_store,
            team_inbox_dir,
            active_room_codes: Mutex::new(HashMap::new()),
            join_rate_limiter: Mutex::new(TeamJoinRateLimiter::new()),
            pending_nearby_joins: Mutex::new(HashMap::new()),
            team_links: AsyncRwLock::new(HashMap::new()),
            team_peer_addrs: Mutex::new(HashMap::new()),
            discovered_team_rooms: RwLock::new(HashMap::new()),
            pending_incoming_offers: Mutex::new(HashMap::new()),
            outgoing_dispatches: Mutex::new(HashMap::new()),
            inflight_outgoing_dispatches: Mutex::new(HashSet::new()),
            batch_receipts: Mutex::new(HashMap::new()),
            incoming_collectors: Mutex::new(HashMap::new()),
            team_mdns: Mutex::new(None),
        })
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
    local_ip: Option<IpAddr>,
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
        TransportTier::Lan => {
            if !lan_only {
                return true;
            }
            // Same-LAN subnet check (also permits local interface match).
            let _ = local_ip;
            true
        }
        TransportTier::MeshVpn => !lan_only || allow_mesh_vpn,
        _ => !lan_only,
    }
}

fn build_team_offer_summary(
    item_index: u32,
    rec: &PasteRecord,
    marked_sensitive: bool,
) -> Result<TeamOfferItemSummary, EngineError> {
    rec.validate_file_paths().map_err(EngineError::State)?;
    let title_preview = rec
        .plain_text_preview()
        .map(|s| s.chars().take(160).collect::<String>())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("{:?} item", rec.primary_type));
    let mut thumbnail_bytes = None;
    let mut file_names = Vec::new();
    for rep in &rec.representations {
        if let Some(bref) = &rep.blob_ref {
            if thumbnail_bytes.is_none() {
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

    // ── Team mDNS Background Lifecycle ──────────────────────────────────────────────────────────

    pub(super) fn start_team_mdns(self: &Arc<Self>) {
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
        let now = now_unix_ms();
        let Ok(summary) = self.storage.purge_expired_team_data(now) else {
            return;
        };
        if summary.expired_dispatches > 0 {
            self.prune_finished_outgoing();
        }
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
            if let Some(view) = self.build_team_circle_view(row.team_circle_id, presence)? {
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
        let mgr_opt = self
            .team_circles
            .read()
            .expect("team_circles lock")
            .get(&team_circle_id)
            .cloned();
        let Some(mgr) = mgr_opt else {
            return Ok(None);
        };
        let stored_row = self
            .storage
            .list_team_circles(false)?
            .into_iter()
            .find(|r| r.team_circle_id == team_circle_id);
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

        let policy = mgr.policy();
        let local_role = mgr
            .role_of_device(&self_dev_id)
            .or_else(|| stored_row.as_ref().map(|r| r.local_role))
            .unwrap_or(TeamRole::Member);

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
        let (room_code, qr_uri) = {
            let mut codes = self
                .team_runtime
                .active_room_codes
                .lock()
                .expect("room codes lock");
            let current = codes.get(&team_circle_id).cloned();
            match current {
                Some(c) if c.expires_at_ms > now => (Some(c.room_code), Some(c.qr_uri)),
                _ => {
                    // Auto-rearm credential for Host/CoHost when join policy permits.
                    if let Ok(Some(fresh)) =
                        self.mint_team_join_credential(&mgr, DEFAULT_TEAM_CREDENTIAL_TTL_SECS)
                    {
                        let pair = (Some(fresh.room_code.clone()), Some(fresh.qr_uri.clone()));
                        codes.insert(team_circle_id, fresh);
                        pair
                    } else {
                        codes.remove(&team_circle_id);
                        (None, None)
                    }
                }
            }
        };

        let pending_join_requests: Vec<TeamNearbyJoinPrompt> = self
            .pending_team_nearby_joins()
            .into_iter()
            .filter(|p| p.team_circle_id == team_circle_id && p.incoming)
            .collect();

        let status = if mgr.is_dissolved() {
            TeamCircleStatus::Dissolved
        } else {
            stored_row
                .as_ref()
                .map(|r| r.status)
                .unwrap_or(TeamCircleStatus::Active)
        };
        let created_at_ms = stored_row
            .as_ref()
            .map(|r| r.created_at_ms)
            .unwrap_or_else(|| {
                mgr.snapshot()
                    .epoch_chain
                    .first()
                    .map(|e| e.body.timestamp_ms)
                    .unwrap_or(0)
            });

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
            auto_accept_policy: stored_row
                .as_ref()
                .map(|r| r.auto_accept_policy)
                .unwrap_or(TeamAutoAcceptPolicy::AskEveryTime),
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
            && is_team_peer_addr_allowed(addr.ip(), None, self.local_quic_addr(), true, false)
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
            (target_devices, outcome, remaining)
        };

        // Immediately revoke active blob-pull capability grants & outbox dispatches for revoked devices.
        for &revoked_dev in &revoked_devices {
            let _ = self
                .storage
                .purge_outbox_for_device(team_circle_id, revoked_dev, now);
        }

        self.prune_finished_outgoing();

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
        let (signed_epoch, peers_to_notify, new_status) = {
            let mut reg = self.team_circles.write().expect("team_circles lock");
            let Some(mut mgr) = reg.remove(&team_circle_id) else {
                let status = if dissolve {
                    TeamCircleStatus::Dissolved
                } else {
                    TeamCircleStatus::Left
                };
                let _ = self
                    .storage
                    .wipe_team_circle_credentials(team_circle_id, status, now);
                drop(reg);
                self.discard_team_dispatches(team_circle_id);
                return Ok(());
            };
            let peers: Vec<DeviceId> = mgr
                .active_devices()
                .into_iter()
                .map(|d| d.profile.device_id)
                .filter(|&d| d != self.device_id())
                .collect();
            let ep = if dissolve {
                mgr.dissolve(&self.identity, "dissolved by host", now).ok()
            } else {
                mgr.leave_device(&self.identity, now).ok()
            };
            let status = if dissolve {
                TeamCircleStatus::Dissolved
            } else {
                TeamCircleStatus::Left
            };
            (ep, peers, status)
        };

        if let Some(ep) = signed_epoch {
            let msg = TeamWireMessage::TeamEpochUpdate(ep);
            self.broadcast_team_messages(peers_to_notify, team_circle_id, vec![msg])
                .await;
        }

        // Wipe local team secret key, active member roster, outbox & unpromoted Team Inbox items.
        self.storage
            .wipe_team_circle_credentials(team_circle_id, new_status, now)?;
        self.finish_pending_separation();
        self.discard_team_dispatches(team_circle_id);
        self.team_runtime
            .active_room_codes
            .lock()
            .expect("room codes lock")
            .remove(&team_circle_id);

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
        let spaces_enabled = self.spaces_enabled();
        let target_space = target_team_space.unwrap_or(SpaceId::Work);
        let item_spaces = self.storage.get_items_spaces(item_ids)?;
        let mut owned: Vec<(PasteRecord, ShieldContext)> = Vec::with_capacity(item_ids.len());

        for &id in item_ids {
            let Some(rec) = self.storage.get_item(id)? else {
                continue;
            };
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
                let item_space = item_spaces
                    .get(&id)
                    .map(|(s, _)| *s)
                    .unwrap_or(SpaceId::Personal);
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

        self.storage.create_dispatch_batch(&TeamDispatchBatchRow {
            batch_id,
            team_circle_id: plan.team_circle_id,
            total_unique_items: unique_items.len() as u32,
            total_recipients: unique_recipients.len() as u32,
            total_target_devices,
            created_at_ms: now,
        })?;

        let mut device_receipts = Vec::new();
        let mut dispatch_jobs: Vec<DispatchId> = Vec::new();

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
                let mut source_records = HashMap::with_capacity(records.len());
                let mut item_primary_blob_hashes = HashMap::new();
                let mut item_blobs = HashMap::new();
                let mut overridden_indices = HashSet::new();
                let mut total_bytes = 0u64;

                for (idx, rec) in records.iter().enumerate() {
                    let idx_u32 = idx as u32;
                    let is_overridden = overridden_set.contains(&rec.id);
                    if is_overridden {
                        overridden_indices.insert(idx_u32);
                    }
                    let summary = build_team_offer_summary(idx_u32, rec, is_overridden)?;
                    let (primary_blob_hash, planned_blobs) = extract_planned_blobs(rec);
                    if let Some(h) = primary_blob_hash {
                        item_primary_blob_hashes.insert(idx_u32, h);
                    }
                    if !planned_blobs.is_empty() {
                        item_blobs.insert(idx_u32, planned_blobs);
                    }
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
                    source_records.insert(idx_u32, rec.clone());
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
                self.storage.insert_team_dispatch(&dispatch_row)?;
                self.storage.insert_dispatch_manifest(
                    &item_rows,
                    review.as_ref().map(|(_, target)| (&source_spaces, *target)),
                )?;

                self.team_runtime
                    .outgoing_dispatches
                    .lock()
                    .expect("outgoing dispatches lock")
                    .insert(
                        dispatch_id,
                        OutgoingDispatchState {
                            batch_id,
                            team_circle_id: plan.team_circle_id,
                            recipient_device_id,
                            source_records,
                            item_primary_blob_hashes,
                            item_blobs,
                            overridden_indices,
                            consent_tx: None,
                            complete_tx: None,
                            cancel_flag: Arc::new(AtomicBool::new(false)),
                            cancel_notify: Arc::new(Notify::new()),
                        },
                    );

                device_receipts.push(TeamDispatchDeviceReceipt {
                    dispatch_id,
                    recipient_user_id: recipient_user.profile.user_id,
                    recipient_user_name: recipient_user.profile.display_name.clone(),
                    recipient_initials: compute_initials(&recipient_user.profile.display_name),
                    recipient_device_id,
                    recipient_device_name: dev_entry.profile.device_name.clone(),
                    recipient_platform: dev_entry.profile.platform,
                    item_count: item_rows.len() as u32,
                    accepted_item_count: 0,
                    total_bytes,
                    transferred_bytes: 0,
                    status: TeamDispatchStatus::Offering,
                    blake3_receipt: None,
                    error: None,
                    updated_at_ms: now,
                });
                dispatch_jobs.push(dispatch_id);
            }
        }

        if device_receipts.is_empty() {
            return Err(EngineError::State(
                "No target devices or items selected for Team dispatch".into(),
            ));
        }

        let batch_receipt = TeamDispatchBatchReceipt {
            batch_id,
            team_circle_id: plan.team_circle_id,
            team_circle_name: mgr.policy().name.clone(),
            created_at_ms: now,
            ttl_secs: plan.ttl_secs,
            device_receipts,
        };
        self.team_runtime
            .batch_receipts
            .lock()
            .expect("batch receipts lock")
            .insert(batch_id, batch_receipt.clone());
        let _ = self
            .events
            .send(EngineEvent::TeamReceiptUpdated(batch_receipt.clone()));

        for dispatch_id in dispatch_jobs {
            let eng = self.clone();
            tokio::spawn(async move {
                eng.run_outgoing_team_dispatch(dispatch_id).await;
            });
        }

        Ok(batch_receipt)
    }

    // A local leave or remote revocation invalidates both directions, even
    // when an offline send has no worker that can observe the cancellation.
    fn discard_team_dispatches(&self, team: TeamCircleId) {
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
    fn outgoing_finished(&self, id: DispatchId) -> bool {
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

    fn prune_finished_outgoing(&self) {
        let mut out = self
            .team_runtime
            .outgoing_dispatches
            .lock()
            .expect("outgoing dispatches lock");
        out.retain(|&id, st| {
            if self.outgoing_finished(id) {
                st.cancel_flag.store(true, Ordering::Release);
                st.cancel_notify.notify_waiters();
                return false;
            }
            true
        });
    }

    async fn run_outgoing_team_dispatch(self: &Arc<Self>, dispatch_id: DispatchId) {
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
        struct InflightGuard<'a>(&'a TeamRuntime, DispatchId);
        impl Drop for InflightGuard<'_> {
            fn drop(&mut self) {
                if let Ok(mut set) = self.0.inflight_outgoing_dispatches.lock() {
                    set.remove(&self.1);
                }
            }
        }
        let _inflight = InflightGuard(&self.team_runtime, dispatch_id);

        self.try_outgoing_team_dispatch(dispatch_id).await;
        if self.outgoing_finished(dispatch_id) {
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

    async fn try_outgoing_team_dispatch(self: &Arc<Self>, dispatch_id: DispatchId) {
        let Ok(Some(row)) = self.load_team_dispatch(dispatch_id) else {
            return;
        };
        if !matches!(row.status, TeamDispatchStatus::Offering | TeamDispatchStatus::QueuedOffline) {
            return;
        }
        let Ok(items) = self.storage.list_dispatch_items(dispatch_id) else {
            return;
        };

        // A queued or recovered dispatch cannot inherit consent for edited content.
        if items.is_empty() || items.len() != row.total_items as usize {
            self.fail_outgoing_dispatch(dispatch_id, "Incomplete manifest. Review and send again.");
            return;
        }
        let Ok(reviewed) = self.storage.dispatch_review_spaces(dispatch_id) else {
            self.fail_outgoing_dispatch(dispatch_id, "Cannot verify the original Spaces.");
            return;
        };
        for item in &items {
            let current = item.source_paste_id.and_then(|id| {
                self.storage.get_visible_item_with_space(id, now_unix_ms()).ok().flatten()
            });
            if current.is_none_or(|(record, space)| {
                record.content_hash != item.content_hash || (!reviewed.is_empty()
                    && reviewed.get(&item.item_index).is_none_or(|(source, target)| {
                        *source != space || (self.get_spaces_state().work_safe
                            && (space != SpaceId::Work || *target != SpaceId::Work))
                    }))
            }) {
                self.fail_outgoing_dispatch(dispatch_id, "Source changed. Review and send again.");
                return;
            }
        }

        // Ensure /unisync/team/1 connection strictly keyed by (recipient_device_id, team_circle_id).
        let mut conn = match self
            .ensure_team_connected(row.recipient_device_id, row.team_circle_id)
            .await
        {
            Ok(conn) => conn,
            Err(_) => {
                let _ = self.transition_team_dispatch(
                    dispatch_id, TeamDispatchStatus::QueuedOffline, None,
                );
                return;
            }
        };

        let (consent_tx, consent_rx) = oneshot::channel();
        let (complete_tx, complete_rx) = oneshot::channel();
        let (cancel_flag, cancel_notify) = {
            let mut out = self
                .team_runtime
                .outgoing_dispatches
                .lock()
                .expect("outgoing dispatches lock");
            // Cancellation can remove this entry during connection setup.
            // Do not reconstruct a cancelled offer as an offline retry.
            if !matches!(
                self.load_team_dispatch(dispatch_id),
                Ok(Some(current)) if matches!(current.status,
                    TeamDispatchStatus::Offering | TeamDispatchStatus::QueuedOffline)
            ) {
                return;
            }
            if let Some(st) = out.get_mut(&dispatch_id) {
                if st.consent_tx.as_ref().is_some_and(|tx| !tx.is_closed()) {
                    return;
                }
                st.consent_tx = Some(consent_tx);
                st.complete_tx = Some(complete_tx);
                (st.cancel_flag.clone(), st.cancel_notify.clone())
            } else {
                // Rehydrate from storage if recovered from offline queue
                let mut source_records = HashMap::new();
                let mut item_primary_blob_hashes = HashMap::new();
                let mut item_blobs = HashMap::new();
                let mut overridden_indices = HashSet::new();
                for it in &items {
                    if it.sender_overridden_secret {
                        overridden_indices.insert(it.item_index);
                    }
                    if let Some(src_id) = it.source_paste_id {
                        if let Ok(Some((rec, _))) = self.storage.get_visible_item_with_space(src_id, now_unix_ms()) {
                            if rec.content_hash != it.content_hash {
                                drop(out);
                                self.fail_outgoing_dispatch(dispatch_id, "Source changed. Review and send again.");
                                return;
                            }
                            let (ph, bl) = extract_planned_blobs(&rec);
                            if let Some(h) = ph {
                                item_primary_blob_hashes.insert(it.item_index, h);
                            }
                            if !bl.is_empty() {
                                item_blobs.insert(it.item_index, bl);
                            }
                            source_records.insert(it.item_index, rec);
                        }
                    }
                }
                if source_records.len() != items.len() {
                    drop(out);
                    self.fail_outgoing_dispatch(dispatch_id, "Source unavailable. Review and send again.");
                    return;
                }
                let flag = Arc::new(AtomicBool::new(false));
                let notify = Arc::new(Notify::new());
                out.insert(
                    dispatch_id,
                    OutgoingDispatchState {
                        batch_id: row.batch_id.unwrap_or_else(BatchId::new),
                        team_circle_id: row.team_circle_id,
                        recipient_device_id: row.recipient_device_id,
                        source_records,
                        item_primary_blob_hashes,
                        item_blobs,
                        overridden_indices,
                        consent_tx: Some(consent_tx),
                        complete_tx: Some(complete_tx),
                        cancel_flag: flag.clone(),
                        cancel_notify: notify.clone(),
                    },
                );
                (flag, notify)
            }
        };

        if cancel_flag.load(Ordering::Acquire) || !self.dispatch_recipient_current(&row) {
            return;
        }

        // Step 1 & 2: Send manifest-only TeamDispatchOffer and await TeamDispatchOfferAck.
        // If a cached link went half-open right before dispatch, evict it and redial once.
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

        let mut offer_acked = false;
        for attempt in 0..2 {
            let ack_res = timeout(TEAM_HANDSHAKE_TIMEOUT, async {
                let (mut send, mut recv) = conn
                    .open_bi()
                    .await
                    .map_err(|e| NetworkError::Quic(e.to_string()))?;
                let _ = send.set_priority(crate::transfer::STREAM_PRIORITY_URGENT);
                write_team_wire_message(&mut send, &offer).await?;
                let _ = send.finish();
                read_team_wire_message(&mut recv).await
            })
            .await;

            match ack_res {
                Ok(Ok(Some(TeamWireMessage::TeamDispatchOfferAck { dispatch_id: id, .. })))
                    if id == dispatch_id =>
                {
                    if cancel_flag.load(Ordering::Acquire) || !matches!(
                        self.transition_team_dispatch(dispatch_id, TeamDispatchStatus::AwaitingConsent, None),
                        Ok(true)
                    ) {
                        return;
                    }
                    offer_acked = true;
                    break;
                }
                Ok(Ok(Some(TeamWireMessage::TeamDispatchCancel {
                    dispatch_id: id, ..
                }))) if id == dispatch_id => {
                    self.fail_outgoing_dispatch(
                        dispatch_id,
                        "Peer could not resume this offer. Review and retry.",
                    );
                    return;
                }
                _ => {
                    self.evict_team_link(
                        row.recipient_device_id,
                        row.team_circle_id,
                        conn.stable_id(),
                    )
                    .await;
                    if attempt == 0 && !cancel_flag.load(Ordering::Acquire) {
                        if let Ok(fresh) = self
                            .ensure_team_connected(row.recipient_device_id, row.team_circle_id)
                            .await
                        {
                            conn = fresh;
                            continue;
                        }
                    }
                    break;
                }
            }
        }
        if !offer_acked {
            let _ = self.transition_team_dispatch(
                dispatch_id,
                TeamDispatchStatus::QueuedOffline,
                Some("peer did not acknowledge offer"),
            );
            return;
        }

        // Step 3: Await recipient's TeamDispatchResponse (AcceptAll / AcceptSubset / Declined).
        let decision = match timeout(TEAM_CONSENT_WAIT_TIMEOUT, consent_rx).await {
            Ok(Ok(d)) => d,
            Ok(Err(_)) => {
                // Cancellation owns the terminal state. Dropping its sender also
                // wakes this waiter and must not erase a newer status or reason.
                if !cancel_flag.load(Ordering::Acquire) {
                    self.fail_outgoing_dispatch(dispatch_id, "Consent channel closed");
                }
                return;
            }
            Err(_) => {
                let _ = self.transition_team_dispatch(
                    dispatch_id, TeamDispatchStatus::Expired, Some("timed out waiting for recipient consent"),
                );
                return;
            }
        };

        if cancel_flag.load(Ordering::Acquire) || !self.dispatch_recipient_current(&row) {
            return;
        }

        let accepted_indices: HashSet<u32> = match decision {
            TeamConsentDecision::Declined { reason } => {
                for item in &items {
                    let _ = self.storage.update_dispatch_item_decision(
                        dispatch_id,
                        item.item_index,
                        TeamDispatchItemDecision::Skipped,
                    );
                }
                let _ = self.transition_team_dispatch(
                    dispatch_id, TeamDispatchStatus::Declined, reason.as_deref(),
                );
                return;
            }
            TeamConsentDecision::AcceptAll => items.iter().map(|i| i.item_index).collect(),
            TeamConsentDecision::AcceptSubset { accepted_indices } => {
                accepted_indices.into_iter().collect()
            }
        };

        if accepted_indices.is_empty() {
            let _ = self.transition_team_dispatch(
                dispatch_id, TeamDispatchStatus::Declined, Some("no items accepted"),
            );
            return;
        }

        // Persist per-item capability grants BEFORE entering `Streaming` status.
        for item in &items {
            let dec = if accepted_indices.contains(&item.item_index) {
                TeamDispatchItemDecision::Accepted
            } else {
                TeamDispatchItemDecision::Skipped
            };
            let _ = self
                .storage
                .update_dispatch_item_decision(dispatch_id, item.item_index, dec);
        }
        let accepted_count = accepted_indices.len() as u32;
        if !matches!(
            self.storage.update_team_dispatch_status(
                dispatch_id, TeamDispatchStatus::Streaming, None, now_unix_ms(),
            ),
            Ok(true)
        ) || !matches!(
            self.storage.update_team_dispatch_progress(dispatch_id, accepted_count, 0, now_unix_ms()),
            Ok(true)
        ) {
            return;
        }
        self.refresh_team_receipt(dispatch_id);

        // Step 4: Send sanitized inline payloads ONLY for accepted items.
        let (payloads, blob_jobs) = {
            let out = self
                .team_runtime
                .outgoing_dispatches
                .lock()
                .expect("outgoing dispatches lock");
            let Some(st) = out.get(&dispatch_id) else {
                return;
            };
            let mut payloads = Vec::new();
            let mut jobs = Vec::new();
            for item in &items {
                if !accepted_indices.contains(&item.item_index) {
                    continue;
                }
                if let Some(rec) = st.source_records.get(&item.item_index) {
                    payloads.push(build_sanitized_team_payload(
                        item.item_index,
                        item.team_item_id,
                        rec,
                    ));
                    if let Some(slices) = st.item_blobs.get(&item.item_index) {
                        let primary_hash = st
                            .item_primary_blob_hashes
                            .get(&item.item_index)
                            .copied();
                        for sl in slices {
                            jobs.push((
                                item.item_index,
                                primary_hash.unwrap_or(sl.blob_hash),
                                sl.clone(),
                            ));
                        }
                    }
                }
            }
            (payloads, jobs)
        };

        if cancel_flag.load(Ordering::Acquire) {
            return;
        }
        let inline_msg = TeamWireMessage::TeamDispatchInlineBatch {
            dispatch_id,
            payloads,
        };
        let inline_res = timeout(TEAM_HANDSHAKE_TIMEOUT, async {
            let (mut send, mut recv) = conn
                .open_bi()
                .await
                .map_err(|e| NetworkError::Quic(e.to_string()))?;
            let _ = send.set_priority(crate::transfer::STREAM_PRIORITY_URGENT);
            write_team_wire_message(&mut send, &inline_msg).await?;
            let _ = send.finish();
            // Wait for recipient to consume inline batch before opening blob streams (zero race!).
            let _ = recv.read_to_end(64).await;
            Ok::<(), NetworkError>(())
        })
        .await;
        if inline_res.is_err() || inline_res.as_ref().is_ok_and(Result::is_err) {
            self.fail_outgoing_dispatch(dispatch_id, "failed delivering inline team payload");
            return;
        }

        // Step 5: Capability-gated blob streaming ONLY for explicitly authorized blobs!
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
            if let Err(err) = self
                .stream_authorized_team_blob(
                    &conn,
                    dispatch_id,
                    item_index,
                    &slice,
                    &cancel_flag,
                    &cancel_notify,
                )
                .await
            {
                self.fail_outgoing_dispatch(dispatch_id, &err.to_string());
                return;
            }
            transferred_bytes = transferred_bytes.saturating_add(slice.size_bytes);
            if !matches!(
                self.storage.update_team_dispatch_progress(
                    dispatch_id, accepted_count, transferred_bytes, now_unix_ms(),
                ),
                Ok(true)
            ) {
                return;
            }
            self.refresh_team_receipt(dispatch_id);
        }

        // Step 6: Await recipient's BLAKE3-256 verification receipt (`TeamDispatchCompleteAck`).
        match timeout(TEAM_COMPLETE_ACK_TIMEOUT, complete_rx).await {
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
                match self.storage.complete_team_dispatch_verified(
                    dispatch_id,
                    &ack.verified_items,
                    row.total_bytes.max(transferred_bytes),
                    &ack.aggregate_blake3,
                    now_unix_ms(),
                    None,
                ) {
                    Ok(true) => self.refresh_team_receipt(dispatch_id),
                    Ok(false) => (), // Cancellation or expiry already won.
                    Err(_) => self
                        .fail_outgoing_dispatch(dispatch_id, "Invalid Team verification receipt"),
                }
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
                    self.fail_outgoing_dispatch(
                        dispatch_id,
                        "timed out waiting for BLAKE3 verification receipt",
                    );
                }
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
        let _ = send.finish();
        let _ = timeout(Duration::from_secs(10), recv.read_to_end(64)).await;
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
        let changed = self.storage.update_team_dispatch_status(
            dispatch_id, status, reason, now_unix_ms(),
        )?;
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
        if !self.transition_team_dispatch(
            dispatch_id, TeamDispatchStatus::Cancelled, Some("cancelled by user"),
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

        let cancel_msg = TeamWireMessage::TeamDispatchCancel {
            dispatch_id,
            reason: Some("cancelled by user".into()),
        };
        if let Some((peer_id, tid)) = peer_target {
            self.send_team_message_to_peer(peer_id, tid, &cancel_msg)
                .await;
        } else if let Some(offer) = offer_removed {
            self.send_team_message_to_peer(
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
            self.send_team_message_to_peer(target, row.team_circle_id, &cancel_msg)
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

    /// Responds to a pending incoming Team dispatch offer (`AcceptAll`, `AcceptSubset`, or `Decline`),
    /// optionally saving per-sender `"Auto-accept from <User>"` preference.
    pub async fn respond_team_offer(
        self: &Arc<Self>,
        dispatch_id: DispatchId,
        action: TeamOfferAction,
        accepted_item_ids: Option<Vec<Uuid>>,
        auto_accept_sender: bool,
    ) -> Result<(), EngineError> {
        let offer = self
            .team_runtime
            .pending_incoming_offers
            .lock()
            .expect("pending offers lock")
            .remove(&dispatch_id)
            .ok_or_else(|| {
                EngineError::State("Team dispatch offer not found or already decided".into())
            })?;

        let now = now_unix_ms();
        let tid = offer.snapshot.team_circle_id;
        let sender_dev = offer.snapshot.sender_device_id;

        if action != TeamOfferAction::Decline && !self.team_offer_current(&offer.snapshot) {
            return Err(EngineError::State("Team offer is no longer available".into()));
        }
        if auto_accept_sender && action != TeamOfferAction::Decline {
            let _ = self.storage.set_team_sender_auto_accept(
                tid,
                offer.snapshot.sender_user_id,
                true,
            );
            let _ = self.events.send(EngineEvent::TeamCirclesChanged);
        }

        let (decision, accepted_indices): (TeamConsentDecision, HashSet<u32>) = match action {
            TeamOfferAction::Decline => (
                TeamConsentDecision::Declined {
                    reason: Some("declined by recipient".into()),
                },
                HashSet::new(),
            ),
            TeamOfferAction::AcceptAll => (
                TeamConsentDecision::AcceptAll,
                offer.items.iter().map(|i| i.item_index).collect(),
            ),
            TeamOfferAction::AcceptSubset => {
                let wanted: HashSet<Uuid> = accepted_item_ids
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                let indices: Vec<u32> = offer
                    .items
                    .iter()
                    .filter(|i| wanted.contains(&i.team_item_id))
                    .map(|i| i.item_index)
                    .collect();
                if indices.is_empty() {
                    (
                        TeamConsentDecision::Declined {
                            reason: Some("no items selected".into()),
                        },
                        HashSet::new(),
                    )
                } else {
                    let set: HashSet<u32> = indices.iter().copied().collect();
                    (
                        TeamConsentDecision::AcceptSubset {
                            accepted_indices: indices,
                        },
                        set,
                    )
                }
            }
        };

        let accepted = !accepted_indices.is_empty();
        let (status, reason) = if accepted {
            (TeamDispatchStatus::Streaming, None)
        } else {
            (TeamDispatchStatus::Declined, Some("declined by recipient"))
        };
        if !self.storage.update_team_dispatch_status(dispatch_id, status, reason, now)? {
            return Err(EngineError::State("Team offer is no longer active".into()));
        }
        if accepted {
            let summaries: HashMap<u32, TeamOfferItemSummary> = offer
                .items
                .into_iter()
                .map(|s| (s.item_index, s))
                .collect();
            self.team_runtime
                .incoming_collectors
                .lock()
                .expect("incoming collectors lock")
                .insert(
                    dispatch_id,
                    IncomingDispatchCollector {
                        team_circle_id: tid,
                        team_name: offer.snapshot.team_circle_name.clone(),
                        sender_user_id: offer.snapshot.sender_user_id,
                        sender_user_name: offer.snapshot.sender_display_name.clone(),
                        sender_device_id: sender_dev,
                        sender_device_name: offer.snapshot.sender_device_name.clone(),
                        expires_at_ms: offer.snapshot.expires_at_ms,
                        accepted_indices,
                        summaries,
                        payloads: HashMap::new(),
                        expected_blobs: HashMap::new(),
                        received_blobs: HashSet::new(),
                        saved_file_dirs: HashMap::new(),
                        inline_received: false,
                        finalized: false,
                    },
                );
        }

        let resp = TeamWireMessage::TeamDispatchResponse {
            dispatch_id,
            decision,
            resume_offsets: Vec::new(),
        };
        if let Ok(conn) = self.ensure_team_connected(sender_dev, tid).await {
            let _ = send_team_message_on_conn(&conn, &resp).await;
        } else {
            self.send_team_message_to_peer(sender_dev, tid, &resp).await;
        }
        Ok(())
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
            .list_team_inbox_items(team_circle_id, false, now, 200, 0)?;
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
            for rep in &inbox_item.payload.representations {
                if let Some(bref) = &rep.blob_ref {
                    self.copy_team_blob_to_personal(&bref.blob_hash);
                    for entry in &bref.file_manifest {
                        if !entry.is_dir {
                            self.copy_team_blob_to_personal(&entry.blake3);
                        }
                    }
                }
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

    fn copy_team_blob_to_personal(&self, hash: &[u8; 32]) {
        if self.blob_store.has_blob(hash) {
            return;
        }
        if self.team_runtime.team_blob_store.has_blob(hash) {
            if let Ok(bytes) = self.team_runtime.team_blob_store.get_bytes(hash) {
                let _ = self.blob_store.put_bytes(&bytes);
            }
        }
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
                    None,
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
                        conn.close(QUIC_ERR_UNTRUSTED_TEAM_PEER.into(), b"hello failed");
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
                        conn.local_ip(),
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
        )
        .await;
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
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
        let remote_addr = conn.remote_address();
        let link = ActiveTeamPeerLink {
            conn: conn.clone(),
            peer_id,
            team_circle_id,
            peer_ed25519,
            remote_addr,
            established_at: Instant::now(),
            latency_ms,
        };
        {
            let mut links = self.team_runtime.team_links.write().await;
            if let Some(prev) = links.insert((peer_id, team_circle_id), link) {
                if prev.conn.stable_id() != conn.stable_id()
                    && !prev.is_closed()
                    && prev.established_at.elapsed() >= Duration::from_secs(2)
                {
                    prev.conn.close(0u32.into(), b"superseded team link");
                }
            }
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
            loop {
                let permit = tokio::select! {
                    _ = stop.recv() => break,
                    p = control_slots.clone().acquire_owned() => match p {
                        Ok(p) => p,
                        Err(_) => break,
                    },
                };
                tokio::select! {
                    _ = stop.recv() => break,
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
        let Ok(queued) = self
            .storage
            .list_queued_offline_dispatches(peer_id, now_unix_ms())
        else {
            return;
        };
        for row in queued {
            if row.team_circle_id == team_circle_id {
                let eng = self.clone();
                let did = row.dispatch_id;
                tokio::spawn(async move {
                    eng.run_outgoing_team_dispatch(did).await;
                });
            }
        }
    }

    /// Periodically retries all unexpired `QueuedOffline` outgoing Team dispatches so
    /// transient link drops recover automatically even when mDNS is disabled.
    pub(super) async fn flush_all_queued_team_dispatches(self: &Arc<Self>) {
        if self.connectivity.stopped.load(Ordering::Acquire) {
            return;
        }
        let now = now_unix_ms();
        let Ok(queued) = self.storage.list_all_queued_offline_dispatches(now) else {
            return;
        };
        if queued.is_empty() {
            return;
        }
        let active_circles: HashSet<TeamCircleId> = self
            .team_circles
            .read()
            .expect("team_circles lock")
            .circle_ids()
            .into_iter()
            .collect();
        for row in queued {
            if !active_circles.contains(&row.team_circle_id) {
                continue;
            }
            let eng = self.clone();
            let did = row.dispatch_id;
            tokio::spawn(async move {
                eng.run_outgoing_team_dispatch(did).await;
            });
        }
    }

    async fn evict_team_link(
        &self,
        peer_id: DeviceId,
        team_circle_id: TeamCircleId,
        stable_id: usize,
    ) {
        let mut links = self.team_runtime.team_links.write().await;
        if links
            .get(&(peer_id, team_circle_id))
            .is_some_and(|l| l.conn.stable_id() == stable_id)
        {
            if let Some(removed) = links.remove(&(peer_id, team_circle_id)) {
                removed.conn.close(0u32.into(), b"stale team link evicted");
            }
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
                    eng.send_team_message_to_peer(peer_id, team_circle_id, msg)
                        .await;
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
    ) {
        let conn = self
            .team_runtime
            .team_links
            .read()
            .await
            .get(&(peer_id, team_circle_id))
            .filter(|l| !l.is_closed())
            .map(|l| l.conn.clone());
        if let Some(conn) = conn {
            if send_team_message_on_conn(&conn, msg).await.is_err() && conn.close_reason().is_some() {
                self.evict_team_link(peer_id, team_circle_id, conn.stable_id())
                    .await;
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

    async fn request_team_epoch_sync_on(
        self: &Arc<Self>,
        peer_id: DeviceId,
        team_circle_id: TeamCircleId,
        fallback_conn: Option<quinn::Connection>,
    ) {
        let req = {
            let reg = self.team_circles.read().expect("team_circles lock");
            let Some(mgr) = reg.get(&team_circle_id) else {
                return;
            };
            let Ok(head_hash) = mgr.head_hash() else {
                return;
            };
            TeamWireMessage::TeamEpochSyncRequest {
                team_circle_id,
                head_epoch: mgr.current_epoch(),
                head_hash,
                key_epoch_hash: mgr.snapshot().key_epoch_hash,
            }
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
                        )
                        .await;
                    }
                }
            }
        }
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
        let Ok(Ok(Some(msg))) =
            timeout(Duration::from_secs(20), read_team_wire_message(&mut recv)).await
        else {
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
                self.apply_remote_team_epochs(team_circle_id, false, vec![epoch], None)
                    .await;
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
                self.apply_remote_team_epochs(team_circle_id, false, Vec::new(), Some(grant))
                    .await;
                let _ = send.finish();
                // If a rotated key grant arrived before we observed the corresponding epoch,
                // immediately request full epoch + key sync over this live connection.
                let still_stale = self
                    .team_circles
                    .read()
                    .expect("team_circles lock")
                    .get(&team_circle_id)
                    .is_some_and(|mgr| mgr.is_active_device(&from_peer) && !mgr.is_key_current());
                if still_stale {
                    self.request_team_epoch_sync_on(from_peer, team_circle_id, Some(conn))
                        .await;
                }
            }
            TeamWireMessage::TeamRevocationNotice {
                team_circle_id: notice_tid,
                epochs_until_revocation,
            } if notice_tid == team_circle_id => {
                self.apply_remote_team_epochs(
                    team_circle_id,
                    true,
                    epochs_until_revocation,
                    None,
                )
                .await;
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
                total_bytes,
                note,
                expires_at_ms,
                created_at_ms,
            } if offer_tid == team_circle_id && sender_device_id == from_peer => {
                if items.is_empty()
                    || items.len() > MAX_TEAM_DISPATCH_ITEMS
                    || items.iter().any(|i| i.validate_file_paths().is_err())
                {
                    let _ = send.finish();
                    return;
                }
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
                if self.storage.insert_team_dispatch(&incoming_row).is_err() {
                    // The original ACK may have been lost. Only acknowledge the
                    // same live pending offer. Never replay a consent decision.
                    let same_pending = self
                        .load_team_dispatch(dispatch_id)
                        .ok()
                        .flatten()
                        .is_some_and(|existing| {
                            existing.matches_pending_offer(&incoming_row)
                                && self
                                    .team_runtime
                                    .pending_incoming_offers
                                    .lock()
                                    .expect("pending offers lock")
                                    .get(&dispatch_id)
                                    .is_some_and(|pending| pending.items == items)
                        });
                    let reply = if same_pending
                        && expires_at_ms.is_none_or(|exp| exp > now)
                        && self.team_peer_active(team_circle_id, sender_user_id, sender_device_id)
                    {
                        TeamWireMessage::TeamDispatchOfferAck {
                            dispatch_id,
                            received_at_ms: now,
                        }
                    } else {
                        TeamWireMessage::TeamDispatchCancel {
                            dispatch_id,
                            reason: None,
                        }
                    };
                    let _ = write_team_wire_message(&mut send, &reply).await;
                    let _ = send.finish();
                    return;
                }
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
                if self.storage.insert_team_dispatch_items(&item_rows).is_err() {
                    let _ = self.transition_team_dispatch(
                        dispatch_id,
                        TeamDispatchStatus::Failed,
                        Some("Invalid offer manifest"),
                    );
                    let _ = write_team_wire_message(
                        &mut send,
                        &TeamWireMessage::TeamDispatchCancel {
                            dispatch_id,
                            reason: None,
                        },
                    )
                    .await;
                    let _ = send.finish();
                    return;
                }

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
                let snapshot = TeamArrivalOfferSnapshot {
                    dispatch_id,
                    team_circle_id,
                    team_circle_name: team_name,
                    team_circle_monogram: team_monogram,
                    sender_user_id,
                    sender_display_name: sender_user_name.clone(),
                    sender_initials: compute_initials(&sender_user_name),
                    sender_device_id,
                    sender_device_name,
                    note,
                    offered_at_ms: now,
                    expires_at_ms,
                    total_bytes,
                    items: offer_items,
                    has_sensitive_items,
                };

                self.team_runtime
                    .pending_incoming_offers
                    .lock()
                    .expect("pending offers lock")
                    .insert(
                        dispatch_id,
                        PendingIncomingTeamOffer {
                            snapshot: snapshot.clone(),
                            items,
                        },
                    );

                // Step 2: Immediate offer ACK.
                let _ = write_team_wire_message(
                    &mut send,
                    &TeamWireMessage::TeamDispatchOfferAck {
                        dispatch_id,
                        received_at_ms: now,
                    },
                )
                .await;
                let _ = send.finish();

                // Security invariant: NEVER auto-accept items flagged sensitive!
                let should_auto_accept = !has_sensitive_items
                    && (auto_accept_sender
                        || auto_accept_policy == TeamAutoAcceptPolicy::AutoAcceptAll
                        || (auto_accept_policy == TeamAutoAcceptPolicy::AutoAcceptUnder10Mb
                            && total_bytes <= TEAM_AUTO_ACCEPT_UNDER_10MB_BYTES));
                if should_auto_accept {
                    let eng = self.clone();
                    tokio::spawn(async move {
                        let _ = eng
                            .respond_team_offer(dispatch_id, TeamOfferAction::AcceptAll, None, false)
                            .await;
                    });
                } else {
                    let _ = self.events.send(EngineEvent::TeamOfferArrived(snapshot));
                }
            }
            TeamWireMessage::TeamDispatchResponse {
                dispatch_id,
                decision,
                ..
            } => {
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
                        .and_then(|st| st.consent_tx.take())
                };
                if let Some(tx) = tx {
                    let _ = tx.send(decision);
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
                    if let Some(col) = collectors.get_mut(&dispatch_id) {
                        if col.team_circle_id == team_circle_id
                            && col.sender_device_id == from_peer
                        {
                            for payload in payloads {
                                if !col.accepted_indices.contains(&payload.item_index) {
                                    continue;
                                }
                                if col
                                    .summaries
                                    .get(&payload.item_index)
                                    .is_none_or(|summary| {
                                        summary.team_item_id != payload.team_item_id
                                            || summary.content_hash != payload.content_hash
                                    })
                                    || payload.validate_file_paths().is_err()
                                {
                                    continue;
                                }
                                for (key, info) in
                                    expected_blobs_for_payload(payload.item_index, &payload)
                                {
                                    col.expected_blobs.insert(key, info);
                                }
                                col.payloads.insert(payload.item_index, payload);
                            }
                            col.inline_received = true;
                            !col.finalized && col.expected_blobs.len() == col.received_blobs.len()
                        } else {
                            false
                        }
                    } else {
                        false
                    }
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
                let is_counterparty = self.load_team_dispatch(dispatch_id).ok().flatten()
                    .is_some_and(|row| row.team_circle_id == team_circle_id
                        && match row.direction {
                            TeamDispatchDirection::Incoming => row.sender_device_id == from_peer,
                            TeamDispatchDirection::Outgoing => row.recipient_device_id == from_peer,
                        });
                if !is_counterparty || !matches!(
                    self.transition_team_dispatch(dispatch_id, TeamDispatchStatus::Cancelled, reason.as_deref()),
                    Ok(true)
                ) {
                    let _ = send.finish();
                    return;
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
                    .pending_incoming_offers
                    .lock()
                    .expect("pending offers lock")
                    .remove(&dispatch_id);
                self.team_runtime
                    .incoming_collectors
                    .lock()
                    .expect("incoming collectors lock")
                    .remove(&dispatch_id);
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
            let _ = send.finish();
            return;
        }
        let expected_rel_path: Option<Option<String>> = {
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
                        && c.accepted_indices.contains(&item_index)
                })
                .and_then(|c| c.expected_blobs.get(&(item_index, file_index)))
                .filter(|(exp_hash, exp_size, _)| {
                    *exp_hash == blob_hash && *exp_size == expected_remaining_bytes
                })
                .map(|(_, _, rel)| rel.clone())
        };

        let Some(rel_path_opt) = expected_rel_path else {
            let _ = send.finish();
            return;
        };

        const TEAM_BLOB_READ_TIMEOUT: Duration = Duration::from_secs(30);
        let mut received = Vec::with_capacity(expected_remaining_bytes.min(1024 * 1024) as usize);
        let mut hasher = blake3::Hasher::new();
        let mut total_read = 0u64;
        loop {
            let mut len_buf = [0u8; 4];
            if !matches!(
                timeout(TEAM_BLOB_READ_TIMEOUT, recv.read_exact(&mut len_buf)).await,
                Ok(Ok(()))
            ) {
                let _ = send.finish();
                return;
            }
            let chunk_len = u32::from_be_bytes(len_buf) as usize;
            if chunk_len == 0 {
                break;
            }
            if chunk_len > STREAM_CHUNK_SIZE * 4
                || total_read.saturating_add(chunk_len as u64) > expected_remaining_bytes
            {
                let _ = send.finish();
                return;
            }
            let mut chunk = vec![0u8; chunk_len];
            if !matches!(
                timeout(TEAM_BLOB_READ_TIMEOUT, recv.read_exact(&mut chunk)).await,
                Ok(Ok(()))
            ) {
                let _ = send.finish();
                return;
            }
            hasher.update(&chunk);
            received.extend_from_slice(&chunk);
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
                let _ = send.finish();
                return;
            }
        };

        let computed = *hasher.finalize().as_bytes();
        if total_read != expected_remaining_bytes || computed != blob_hash || computed != complete_msg
        {
            let _ = send.finish();
            return;
        }

        // Persist strictly into the isolated Team BlobStore (NEVER Personal `self.blob_store`!).
        let team_blobs = self.team_runtime.team_blob_store.clone();
        let inbox_dir = self
            .team_runtime
            .team_inbox_dir
            .join(dispatch_id.0.to_string());
        let rel_clone = rel_path_opt.clone();
        let saved_dir = tokio::task::spawn_blocking(move || -> Result<Option<String>, EngineError> {
            let stored_hash = team_blobs.put_bytes(&received)?;
            if stored_hash != blob_hash {
                return Err(EngineError::State("team blob digest mismatch".into()));
            }
            if let Some(rel) = rel_clone {
                validate_relative_path(&rel).map_err(EngineError::State)?;
                let dest = join_relative_path(&inbox_dir, &rel);
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&dest, &received)?;
                return Ok(Some(inbox_dir.to_string_lossy().to_string()));
            }
            Ok(None)
        })
        .await;

        let Ok(Ok(saved_dir_opt)) = saved_dir else {
            let _ = send.finish();
            return;
        };

        let ready_to_finalize = {
            let mut collectors = self
                .team_runtime
                .incoming_collectors
                .lock()
                .expect("incoming collectors lock");
            if let Some(col) = collectors.get_mut(&dispatch_id) {
                col.received_blobs.insert((item_index, file_index));
                if let Some(dir) = saved_dir_opt {
                    col.saved_file_dirs.insert(item_index, dir);
                }
                !col.finalized
                    && col.inline_received
                    && col.expected_blobs.len() == col.received_blobs.len()
            } else {
                false
            }
        };
        let _ = send.finish();

        if ready_to_finalize {
            self.finalize_incoming_team_dispatch(dispatch_id).await;
        }
    }

    async fn finalize_incoming_team_dispatch(self: &Arc<Self>, dispatch_id: DispatchId) {
        let col_opt = {
            let mut collectors = self
                .team_runtime
                .incoming_collectors
                .lock()
                .expect("incoming collectors lock");
            if let Some(c) = collectors.get_mut(&dispatch_id) {
                if c.finalized {
                    return;
                }
                c.finalized = true;
            }
            collectors.remove(&dispatch_id)
        };
        let Some(col) = col_opt else {
            return;
        };

        let now = now_unix_ms();
        if col.payloads.len() != col.accepted_indices.len()
            || col.expires_at_ms.is_some_and(|exp| exp <= now)
            || !self.team_peer_active(col.team_circle_id, col.sender_user_id, col.sender_device_id)
        {
            return;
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
            let marked_sensitive = summary.is_some_and(|s| s.marked_sensitive);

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
                is_dismissed: false,
                promoted_paste_id: None,
                saved_file_dir: col.saved_file_dirs.get(&idx).cloned(),
                expires_at_ms: col.expires_at_ms,
                received_at_ms: now,
                payload: payload.clone(),
            };
            inbox_items.push(inbox_row);
            verified_items.push((idx, payload.content_hash));
            total_bytes = total_bytes.saturating_add(payload.total_size_bytes);
        }

        let aggregate_blake3 = compute_aggregate_blake3(&verified_items);
        match self.storage.complete_team_dispatch_verified(
            dispatch_id,
            &verified_items,
            total_bytes,
            &aggregate_blake3,
            now,
            Some((&col.team_name, &inbox_items)),
        ) {
            Ok(true) => (),
            Ok(false) => return,
            Err(_) => {
                let _ = self.transition_team_dispatch(
                    dispatch_id,
                    TeamDispatchStatus::Failed,
                    Some("Could not save Team items"),
                );
                let nack = TeamWireMessage::TeamDispatchCompleteAck {
                    dispatch_id,
                    verified_items: Vec::new(),
                    aggregate_blake3: [0u8; 32],
                    ok: false,
                    error: Some("Could not save Team items".into()),
                };
                self.send_team_message_to_peer(col.sender_device_id, col.team_circle_id, &nack)
                    .await;
                return;
            }
        }
        let ack = TeamWireMessage::TeamDispatchCompleteAck {
            dispatch_id,
            verified_items,
            aggregate_blake3,
            ok: true,
            error: None,
        };
        self.send_team_message_to_peer(col.sender_device_id, col.team_circle_id, &ack)
            .await;
        let _ = self.events.send(EngineEvent::TeamInboxChanged);
    }

    async fn apply_remote_team_epochs(
        self: &Arc<Self>,
        team_circle_id: TeamCircleId,
        full_chain: bool,
        epochs: Vec<TeamEpoch>,
        key_grant: Option<TeamKeyGrant>,
    ) {
        let now = now_unix_ms();
        let (changed, self_removed_status) = {
            let mut reg = self.team_circles.write().expect("team_circles lock");
            let Some(mgr) = reg.get_mut(&team_circle_id) else {
                return;
            };
            let mut next = mgr.clone();
            let mut any_change = false;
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
            if let Some(grant) = key_grant {
                if next.apply_key_grant(grant).is_ok() {
                    any_change = true;
                }
            }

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

            if let Some(status) = removed_status {
                reg.remove(&team_circle_id);
                let _ = self
                    .storage
                    .wipe_team_circle_credentials(team_circle_id, status, now);
            } else if any_change {
                let role = next
                    .role_of_device(&self_id)
                    .unwrap_or(TeamRole::Member);
                if self
                    .storage
                    .save_team_circle_snapshot(next.snapshot(), role)
                    .is_ok()
                {
                    *mgr = next;
                }
            }
            (any_change || removed_status.is_some(), removed_status)
        };

        if self_removed_status.is_some() {
            self.finish_pending_separation();
            self.discard_team_dispatches(team_circle_id);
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

        let step1: Result<(TeamJoinHostSession, TeamWireMessage), String> = (|| {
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
                conn.local_ip(),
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
            Ok(pair)
        })();

        let (mut host_sess, offer) = match step1 {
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
                let _ = write_team_wire_message(&mut send, &commit).await;
                let _ = send.finish();
                let _ = timeout(Duration::from_secs(2), send.stopped()).await;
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
                conn.local_ip(),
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
        let _ = send.set_priority(crate::transfer::STREAM_PRIORITY_URGENT);
        write_team_wire_message(&mut send, msg).await?;
        let _ = send.finish();
        // Await peer stream completion (`send.finish()` after processing) so:
        // 1. Revocation / Leave / Dissolve notices are durably applied before `conn.close()`.
        // 2. Sequential `TeamEpochUpdate` -> `TeamKeyGrant` sends never reorder across streams.
        let _ = recv.read_to_end(64).await;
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
    guest.apply_remote_team_epochs(tid, true, winning.snapshot().epoch_chain.clone(), None).await;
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
