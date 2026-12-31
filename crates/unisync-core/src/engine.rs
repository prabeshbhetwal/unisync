mod replication;
mod remote_control;
pub use remote_control::*;
mod nearby_pairing;
mod backup;
mod clipboard_download;
mod clip_export;
mod spaces;
mod team;
mod team_mdns;
#[cfg(test)]
#[path = "engine/v5_tests.rs"]
mod v5_tests;
pub use clipboard_download::{ClipboardDownloadMode, ClipboardDownloadPolicy, ClipboardDownloadPolicyState};
pub use nearby_pairing::{NearbyPairingPrompt, PairingRoute};
pub use spaces::*;
pub use team::*;
pub use team_mdns::{build_team_mdns_records, DiscoveredTeamRoom, TeamMdnsRecordSpec};
use nearby_pairing::{JoinApproval, NearbyPairing, PairingSource};
use crate::backup::BackupError;
use crate::blob_store::{BlobError, BlobStore, ChunkAssembler, FileChunkAssembler};
use crate::circle::{ChainMerge, CircleError, CircleManager, KeyApply, KeyStatus, ReplayOp};
use crate::clock::{now_unix_ms, HlcClock};
use crate::crypto::{CryptoError, DeviceIdentity, PlatformSecretVault, SecretVault};
#[cfg(feature = "iroh-transport")]
use crate::iroh_transport::{read_iroh_message, write_iroh_message, IrohTransport};
use crate::network::{
    enumerate_ranked_endpoints, read_wire_message, write_wire_message, DiscoveredPeer, MAX_UNPAIRED_FRAME_SIZE,
    IncomingConnection, MdnsDiscovery, NetworkError, QuicTransport, DEFAULT_QUIC_PORT,
    QUIC_ERR_UNTRUSTED_PERSONAL_PEER, UNISYNC_PAIR_ALPN,
};
use crate::otp::{
    clipboard_otp, extract_otp, validate_otp_regex, OtpCaptureInput, OtpConfig,
};
use crate::otp_imap::{
    spawn_imap_watcher_with_checkpoint, ImapCheckpoint, ImapError, ImapOtpConfig,
    ImapOtpWatcherHandle, ImapWatcherStatus,
};
use crate::pairing::{
    generate_pin6, generate_qr_secret, AcceptorSessionTable, PairingError, PairingGuard,
    PairingInitiatorSession, ProofCheck,
};
use crate::policy::{
    classify_text, evaluate_capture_policy, CaptureDecision, ClipboardProbe, PrivacyPolicyConfig,
};
use crate::relay_client::RelayClient;
use crate::storage::{ClipboardReadTarget, InsertOutcome, SearchFilter, Storage, StorageError, TaskKind};
use crate::transfer::{
    ack_file, collect_transfer_manifest, disambiguate_root_name, nack_file, receive_file_part,
    stream_open_file, ExistingOfferAction, FileTransferStore, OfferDecision, PeerRecvStream,
    PeerSendStream, ReceivePartParams, ReofferPlan, StreamOpenParams, TransferDirection,
    TransferSnapshot, TransferStatus, Withdrawal,
};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::Instant;
use thiserror::Error;
use tokio::sync::{broadcast, oneshot, Notify, RwLock as AsyncRwLock};
use tracing::{debug, info, warn};
use unisync_protocol::{
    validate_device_name, validate_relative_path, BlobRef, CircleEpoch, CircleId, CircleKeyGrant,
    DeviceId, DeviceProfile, EndpointAddr, FileEntry, OtpChannel, PairingCancel, PairingMessage,
    PairingIntent, PairingMode, PairingOffer, PairingProof, PasteMutation, PasteRecord, PasteRepresentation, PasteType,
    PlatformKind, QrPairingPayload, SharingScope, SmartLens, TransportTier, WireMessage,
    DEFAULT_LOCAL_REF_THRESHOLD_BYTES, DEFAULT_WAN_MAX_FILE_BYTES, FILE_CHUNK_SIZE,
    PROTOCOL_VERSION, UNISYNC_ALPN,
};
use uuid::Uuid;

#[path = "connectivity.rs"]
mod connectivity;
pub use connectivity::PeerDiagnostics;
use connectivity::Connectivity;

/// A mobile Undo applies only to this clip, Space and deletion.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct DeletionRevision {
    item_id: Uuid,
    space: Option<unisync_protocol::SpaceId>,
    change: DeletionChange,
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
enum DeletionChange {
    Local { deleted_at_ms: i64 },
    Synced { revision: unisync_protocol::HlcTimestamp },
}

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("crypto error: {0}")]
    Crypto(#[from] CryptoError),
    #[error("storage error: {0}")]
    Storage(#[from] StorageError),
    #[error("blob error: {0}")]
    Blob(#[from] BlobError),
    #[error("circle error: {0}")]
    Circle(#[from] CircleError),
    #[error("pairing error: {0}")]
    Pairing(#[from] PairingError),
    #[error("network error: {0}")]
    Network(#[from] NetworkError),
    #[error("backup error: {0}")]
    Backup(#[from] BackupError),
    #[error("protocol error: {0}")]
    Protocol(#[from] unisync_protocol::ProtocolError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("IMAP error: {0}")]
    Imap(#[from] ImapError),
    #[error("team circle error: {0}")]
    TeamCircle(#[from] crate::team_circle::TeamCircleError),
    #[error("team join error: {0}")]
    TeamJoin(#[from] crate::team_join::TeamJoinError),
    #[error("Your Circle changed. Check it, then confirm pairing again.")]
    CircleChanged,
    #[error(
        "This device already syncs with other devices, and joining would remove it from that \
         Circle. Confirm that first. If this app does not ask, remove this device from its Circle \
         on one of your other devices, then pair again."
    )]
    LeavesCircle,
    #[error("engine state error: {0}")]
    State(String),
}

/// Shown to the user before this device joins another one.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct PairingJoinDetails {
    /// Name written in the link by whoever made it. `None` for a PIN, or if it cannot safely be
    /// shown.
    pub device_name: Option<String>,
    pub expired: bool,
    /// Joining would take this device out of its current Circle.
    pub leaves_circle: bool,
    pub other_circle_members: usize,
    /// The Circle these details describe, for [`JoinConsent::circle`].
    pub circle: String,
}

/// What the user agreed to when joining another device.
#[derive(Clone, Debug, Default)]
pub struct JoinConsent {
    /// Leave the current Circle although it has other devices.
    pub replace_circle: bool,
    /// The Circle the user was shown ([`PairingJoinDetails::circle`]). The join fails with
    /// [`EngineError::CircleChanged`] if it differs. `None` means the Circle as it is when the
    /// join starts.
    pub circle: Option<String>,
}

/// Inline text/HTML/RTF payload threshold (64 KiB) above which representations spill into
/// `BlobStore` as verified `BlobRef`s so `save_state` (`MAX_BASE_BYTES = 128 KiB`) never aborts.
const MAX_INLINE_REPLICATION_BYTES: usize = 60 * 1024;
/// Short UTF-8 preview retained inline for spilled plain text so FTS5 and UI cards still work.
const MAX_SPILLED_TEXT_PREVIEW_BYTES: usize = 8 * 1024;
/// Maximum inline thumbnail size attached to an image `BlobRef` (64 KiB).
const MAX_INLINE_THUMBNAIL_BYTES: usize = 64 * 1024;
/// Maximum inline CBOR size for `BlobRef::file_manifest` before spilling to a manifest blob.
const MAX_INLINE_MANIFEST_CBOR_BYTES: usize = 96 * 1024;
/// MIME type identifying a CBOR-encoded `Vec<FileEntry>` blob for large folder selections.
pub const SPILLED_MANIFEST_MIME: &str = "application/x-unisync-manifest+cbor";

#[derive(serde::Serialize)]
pub struct FileImage {
    pub index: usize,
    pub relative_path: String,
    pub size_bytes: u64,
}

#[derive(serde::Serialize)]
pub struct FileImagePage {
    pub total: usize,
    pub entries: Vec<FileImage>,
}

#[derive(Clone)]
pub struct EngineConfig {
    pub data_dir: PathBuf,
    pub device_name: String,
    pub platform: PlatformKind,
    pub os_version: String,
    pub app_version: String,
    pub bind_addr: SocketAddr,
    /// Short-lived extension processes leave pending downloads for the full app.
    pub enable_clipboard_download_worker: bool,
    pub enable_mdns: bool,
    pub enable_iroh: bool,
    pub relay_url: Option<String>,
    pub relay_token: Option<String>,
    pub privacy: PrivacyPolicyConfig,
    pub media_ttl_ms: u64,
    pub max_storage_bytes: u64,
    pub local_ref_threshold_bytes: u64,
    pub wan_max_file_bytes: u64,
    pub download_dir: PathBuf,
    pub auto_accept_file_transfers: bool,
    pub url_previews_enabled: bool,
    /// Optional platform secret vault override (e.g. macOS Keychain, Linux libsecret, Android Keystore).
    /// When `None`, defaults to `PlatformSecretVault` in `data_dir/identity.vault`.
    pub secret_vault: Option<Arc<dyn SecretVault>>,
}

impl fmt::Debug for EngineConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EngineConfig")
            .field("data_dir", &self.data_dir)
            .field("device_name", &self.device_name)
            .field("platform", &self.platform)
            .field("os_version", &self.os_version)
            .field("app_version", &self.app_version)
            .field("bind_addr", &self.bind_addr)
            .field("enable_mdns", &self.enable_mdns)
            .field("enable_iroh", &self.enable_iroh)
            .field("relay_url", &self.relay_url)
            .field("relay_token", &self.relay_token.as_ref().map(|_| "<redacted>"))
            .field("privacy", &self.privacy)
            .field("media_ttl_ms", &self.media_ttl_ms)
            .field("max_storage_bytes", &self.max_storage_bytes)
            .field("local_ref_threshold_bytes", &self.local_ref_threshold_bytes)
            .field("wan_max_file_bytes", &self.wan_max_file_bytes)
            .field("download_dir", &self.download_dir)
            .field("auto_accept_file_transfers", &self.auto_accept_file_transfers)
            .field("url_previews_enabled", &self.url_previews_enabled)
            .field("secret_vault", &self.secret_vault.as_ref().map(|_| "<custom>"))
            .finish()
    }
}

impl EngineConfig {
    pub fn default_for(data_dir: PathBuf, device_name: String, platform: PlatformKind) -> Self {
        let download_dir = data_dir.join("received-files");
        Self {
            data_dir,
            device_name,
            platform,
            os_version: std::env::consts::OS.to_string(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), DEFAULT_QUIC_PORT),
            enable_clipboard_download_worker: true,
            enable_mdns: true,
            enable_iroh: true,
            relay_url: None,
            relay_token: None,
            privacy: PrivacyPolicyConfig::default_enabled(),
            media_ttl_ms: 7 * 24 * 60 * 60 * 1000, // 7 days
            max_storage_bytes: 2 * 1024 * 1024 * 1024, // 2 GiB
            local_ref_threshold_bytes: DEFAULT_LOCAL_REF_THRESHOLD_BYTES,
            wan_max_file_bytes: DEFAULT_WAN_MAX_FILE_BYTES,
            download_dir,
            auto_accept_file_transfers: false,
            url_previews_enabled: false,
            secret_vault: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    LocalPasteCaptured(PasteRecord),
    RemotePasteReceived(PasteRecord),
    RemoteHistoryUpdated(PasteRecord),
    ClipboardDeliveryChanged(Uuid),
    ItemMutated(PasteMutation),
    PeerConnected {
        device_id: DeviceId,
        device_name: String,
        tier: TransportTier,
    },
    PeerDisconnected {
        device_id: DeviceId,
    },
    CircleUpdated {
        circle_id: CircleId,
        epoch: u64,
        member_count: usize,
    },
    PeerDiscovered(DiscoveredPeer),
    PeerDiscoveryChanged,
    PairingCompleted {
        peer: DeviceProfile,
        circle_id: CircleId,
        epoch: u64,
    },
    NearbyPairingChanged,
    ClipboardDownloadPolicyChanged,
    ClipboardDownloadAvailabilityChanged(Uuid),
    FileTransferUpdated(TransferSnapshot),
    OtpReceived {
        record: PasteRecord,
        origin_device_name: String,
    },
    ItemExpired {
        item_id: Uuid,
        is_otp: bool,
    },
    TeamOfferArrived(TeamArrivalOfferSnapshot),
    TeamReceiptUpdated(TeamDispatchBatchReceipt),
    TeamCirclesChanged,
    TeamNearbyJoinChanged,
    TeamInboxChanged,
    SpacesChanged(SpacesState),
}

impl EngineEvent {
    /// Returns `true` for high-priority user-facing arrival and lifecycle events that must
    /// never be silently dropped by broadcast ring overflow during heavy background bursts.
    pub fn is_urgent(&self) -> bool {
        match self {
            Self::OtpReceived { .. }
            | Self::TeamOfferArrived(_)
            | Self::RemotePasteReceived(_)
            | Self::PairingCompleted { .. }
            | Self::NearbyPairingChanged
            | Self::TeamNearbyJoinChanged
            | Self::TeamInboxChanged
            | Self::TeamCirclesChanged
            | Self::CircleUpdated { .. }
            | Self::PeerConnected { .. }
            | Self::PeerDisconnected { .. }
            | Self::ItemExpired { is_otp: true, .. } => true,
            Self::FileTransferUpdated(snap) => {
                snap.status == TransferStatus::Offered || snap.is_terminal()
            }
            Self::TeamReceiptUpdated(batch) => batch.device_receipts.iter().any(|d| {
                matches!(
                    d.status,
                    crate::team_storage::TeamDispatchStatus::AcceptedVerified
                        | crate::team_storage::TeamDispatchStatus::Declined
                        | crate::team_storage::TeamDispatchStatus::Cancelled
                        | crate::team_storage::TeamDispatchStatus::Failed
                        | crate::team_storage::TeamDispatchStatus::Expired
                )
            }),
            Self::LocalPasteCaptured(_)
            | Self::RemoteHistoryUpdated(_)
            | Self::ClipboardDeliveryChanged(_)
            | Self::ItemMutated(_)
            | Self::PeerDiscovered(_)
            | Self::PeerDiscoveryChanged
            | Self::ClipboardDownloadPolicyChanged
            | Self::ClipboardDownloadAvailabilityChanged(_)
            | Self::ItemExpired { is_otp: false, .. }
            | Self::SpacesChanged(_) => false,
        }
    }
}

mod events;
use events::EngineEventBus;
pub use events::{ReliableEngineEvent, ReliableEventStream, ReliableTryRecvError, UrgentEventStream};

/// Default rotating lifetime for an active 6-digit pairing PIN (seconds).
pub const DEFAULT_PIN_PAIRING_TTL_SECS: u64 = 30;
/// Default lifetime for an explicit QR pairing offer (seconds).
pub const DEFAULT_QR_PAIRING_TTL_SECS: u64 = 180;

/// Active pairing offer displayed on screen while waiting for a new device to join.
#[derive(Debug, Clone)]
pub struct ActivePairingOffer {
    pub mode: PairingMode,
    pub pin6: Option<String>,
    pub qr_uri: Option<String>,
    pub expires_at_ms: u64,
}

/// Failed pairing attempts, kept so a restart does not clear the lockout.
const PAIRING_FAILURES_KEY: &str = "pairing_failures_v1";
/// Time an unauthenticated device has to complete the pairing handshake.
const PAIRING_EXCHANGE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
/// Time the joining device waits for the other device's user to approve.
const PAIRING_COMMIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(75);

struct PendingAcceptorSecret {
    /// Ask this device's user before a device that proved the code joins.
    ask_first: bool,
    mode: PairingMode,
    secret_bytes: Vec<u8>,
    expires_at_ms: u64,
    /// Sessions started with this code. It is used up once one of them has joined.
    sessions: Vec<[u8; 16]>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CircleSyncMode {
    Push,
    Exchange,
    RevocationOnly,
}

/// Result of [`UniSyncEngine::reconcile_circle_with_peer`].
#[derive(Debug, Clone)]
pub struct CircleReconcileOutcome {
    /// `None` when a reconcile with this peer was already in flight (skipped).
    pub merge: Option<ChainMerge>,
    pub key_status: KeyStatus,
    pub circle_id: CircleId,
    pub epoch: u64,
    /// Epochs this device re-signed from an orphaned branch (sticky revokes / own re-adds).
    pub replayed_epochs: usize,
    /// The adopted head explicitly revoked this device (it reset to a fresh solo circle).
    pub self_revoked: bool,
    /// Live sessions closed because the new head no longer authorizes them.
    pub sessions_closed: usize,
}

/// One dialable pairing route; every route of an attempt shares one replay-safe session.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PairCandidate {
    Direct(SocketAddr),
    #[cfg_attr(not(feature = "iroh-transport"), allow(dead_code))]
    Iroh(String),
}

struct ReconcileInflight<'a> {
    set: &'a Mutex<HashSet<DeviceId>>,
    peer: DeviceId,
}

impl<'a> ReconcileInflight<'a> {
    fn acquire(set: &'a Mutex<HashSet<DeviceId>>, peer: DeviceId) -> Option<Self> {
        if set.lock().expect("reconcile lock").insert(peer) {
            Some(Self { set, peer })
        } else {
            None
        }
    }
}

impl Drop for ReconcileInflight<'_> {
    fn drop(&mut self) {
        if let Ok(mut s) = self.set.lock() {
            s.remove(&self.peer);
        }
    }
}

#[derive(Clone)]
struct ActivePeerLink {
    session: Uuid,
    initiator: DeviceId,
    device_id: DeviceId,
    tier: TransportTier,
    remote_boot_id: Option<Uuid>,
    supports_spaces: bool,
    supports_delete_notices: bool,
    // Only negotiated links have a queue. Serialize requests to the same host.
    remote_control: Option<Arc<tokio::sync::Mutex<()>>>,
    established_at: Instant,
    quic: Option<quinn::Connection>,
    #[cfg(feature = "iroh-transport")]
    iroh: Option<iroh::endpoint::Connection>,
}

const REMOTE_MATERIALIZED_ECHO_WINDOW: std::time::Duration = std::time::Duration::from_secs(10);
const APPLE_UNIVERSAL_ECHO_WINDOW: std::time::Duration = std::time::Duration::from_secs(30);
const LOCAL_MATERIALIZED_ECHO_WINDOW: std::time::Duration = std::time::Duration::from_secs(5);
const MAX_TRACKED_STAGED_PATHS: usize = 2048;

struct MaterializedClipboardRecord {
    origin_device_id: DeviceId,
    primary_type: PasteType,
    content_hash: [u8; 32],
    file_signature: Option<crate::storage::FileManifestSignature>,
    plain_text_hash: Option<[u8; 32]>,
    materialized_at: Instant,
}

struct IdleReplicaScan {
    revision: (u64, i64),
    checked_at: Instant,
}

#[derive(Default)]
struct MaterializedClipboardGuard {
    staging_roots: Vec<PathBuf>,
    staged_paths: HashSet<PathBuf>,
    recent_materialized: Option<MaterializedClipboardRecord>,
}

impl MaterializedClipboardGuard {
    fn register_staging_root(&mut self, root: &Path) {
        let norm = crate::storage::normalize_path_key(root);
        if !self.staging_roots.contains(&norm) {
            self.staging_roots.push(norm);
        }
    }

    fn note_staged_path(&mut self, path: &Path) {
        if self.staged_paths.len() >= MAX_TRACKED_STAGED_PATHS {
            self.staged_paths.clear();
        }
        self.staged_paths
            .insert(crate::storage::normalize_path_key(path));
    }

    fn is_staged_path(&self, normalized: &Path) -> bool {
        if self.staged_paths.contains(normalized) {
            return true;
        }
        self.staging_roots
            .iter()
            .any(|root| normalized.starts_with(root))
    }

    fn note_materialized(&mut self, record: &PasteRecord, plain_text_only: bool) {
        let plain_text_hash = if plain_text_only || !record.primary_type.is_media_or_file() {
            Self::plain_hash(record)
        } else {
            None
        };
        let file_signature = if !plain_text_only && record.primary_type == PasteType::File {
            crate::storage::file_manifest_signature(record)
        } else {
            None
        };
        self.recent_materialized = Some(MaterializedClipboardRecord {
            origin_device_id: record.origin_device_id,
            primary_type: record.primary_type,
            content_hash: record.content_hash,
            file_signature,
            plain_text_hash,
            materialized_at: Instant::now(),
        });
    }

    fn plain_hash(record: &PasteRecord) -> Option<[u8; 32]> {
        let rep = record.representations.iter().find(|rep| {
            matches!(rep.rep_type, PasteType::Text | PasteType::Url | PasteType::Color)
        })?;
        rep.blob_ref.as_ref().map(|blob| blob.blob_hash).or_else(|| {
            let bytes = rep.inline_data.as_deref().filter(|bytes| !bytes.is_empty())?;
            Some(*blake3::hash(bytes).as_bytes())
        })
    }

    fn matches_recent_materialization(
        &self,
        local_device: DeviceId,
        rec: &PasteRecord,
        decision: &CaptureDecision,
    ) -> bool {
        let Some(last) = &self.recent_materialized else {
            return false;
        };
        let window = if last.origin_device_id == local_device {
            LOCAL_MATERIALIZED_ECHO_WINDOW
        } else if matches!(decision, CaptureDecision::CaptureSkippingApplePeers) {
            APPLE_UNIVERSAL_ECHO_WINDOW
        } else {
            REMOTE_MATERIALIZED_ECHO_WINDOW
        };
        if last.materialized_at.elapsed() > window {
            return false;
        }
        match rec.primary_type {
            PasteType::File => last.primary_type == PasteType::File
                && last.content_hash == rec.content_hash
                && last.file_signature == crate::storage::file_manifest_signature(rec),
            PasteType::Image => last.primary_type == PasteType::Image && last.content_hash == rec.content_hash,
            _ => (last.primary_type == rec.primary_type && last.content_hash == rec.content_hash)
                || (last.plain_text_hash.is_some() && last.plain_text_hash == Self::plain_hash(rec)),
        }
    }

    fn clear_materialized(&mut self) {
        self.recent_materialized = None;
    }
}

pub(super) struct IncomingFileStream {
    pub(super) peer_id: DeviceId,
    pub(super) transfer_id: Uuid,
    pub(super) file_index: u32,
    pub(super) start_offset: u64,
    pub(super) expected_remaining_bytes: u64,
    pub(super) wait_for_resume_ready: bool,
    pub(super) send: PeerSendStream,
    pub(super) recv: PeerRecvStream,
}

type LinkGeneration = (bool, usize);

const LOCAL_DEVICE_NAME_KEY: &str = "local_device_name";
const LAST_CONFIG_DEVICE_NAME_KEY: &str = "last_config_device_name";

type AttachmentResumes = HashMap<String, (Weak<tokio::sync::Mutex<()>>, u64)>;

enum OfferSendOutcome {
    ConfirmedPending,
    Decision(OfferDecision),
    Unconfirmed,
    PermanentError(String),
    TransientError,
}

enum WorkerDecisionAbort {
    Cancelled,
    TimedOut,
    Terminal {
        status: TransferStatus,
        reason: String,
    },
}

/// Unified UniSync engine shared across macOS, Windows, Linux, Android (UniFFI), CLI, and MCP.
pub struct UniSyncEngine {
    boot_id: Uuid,
    runtime: tokio::runtime::Handle,
    config: RwLock<EngineConfig>,
    identity: DeviceIdentity,
    clock: HlcClock,
    storage: Arc<Storage>,
    blob_store: BlobStore,
    blob_lifecycle: tokio::sync::RwLock<()>,
    attachment_resumes: Arc<Mutex<AttachmentResumes>>,
    circle: Arc<RwLock<Option<CircleManager>>>,
    team_circles: Arc<RwLock<crate::team_circle::TeamCircleRegistry>>,
    team_runtime: Arc<team::TeamRuntime>,
    spaces_runtime: Arc<spaces::SpacesRuntime>,
    quic: Arc<QuicTransport>,
    #[cfg(feature = "iroh-transport")]
    iroh: RwLock<Option<Arc<IrohTransport>>>,
    mdns: Mutex<Option<MdnsDiscovery>>,
    relay: RwLock<Option<RelayClient>>,
    pairing_guard: Mutex<PairingGuard>,
    pending_pairing: Mutex<Option<PendingAcceptorSecret>>,
    pairing_sessions: Mutex<AcceptorSessionTable>,
    /// Sessions opened with a code whose owner chose not to be asked. Anything else asks.
    pre_approved_sessions: Mutex<HashMap<[u8; 16], Instant>>,
    nearby_pairing: NearbyPairing,
    reconcile_inflight: Mutex<HashSet<DeviceId>>,
    peer_links: Arc<AsyncRwLock<HashMap<DeviceId, ActivePeerLink>>>,
    connectivity: Connectivity,
    replica_pages: Mutex<HashMap<DeviceId, String>>,
    idle_replica_scans: Mutex<HashMap<DeviceId, IdleReplicaScan>>,
    delete_notice_scans: Mutex<HashMap<DeviceId, (Instant, u8)>>,
    replica_hello_cache: Mutex<HashMap<DeviceId, (LinkGeneration, bool)>>,
    replica_wake: Notify,
    live_sends: Mutex<HashMap<DeviceId, bool>>,
    mailbox_wake: Arc<Notify>,
    legacy_replica_peers: Mutex<HashSet<DeviceId>>,
    clipboard_downloads: clipboard_download::ClipboardDownloads,
    remote_control: remote_control::RemoteControl,
    transfers: Arc<FileTransferStore>,
    materialized_clipboard: Mutex<MaterializedClipboardGuard>,
    revision_capable_peers: Mutex<HashSet<DeviceId>>,
    otp_config: RwLock<OtpConfig>,
    imap_watcher: Mutex<Option<ImapOtpWatcherHandle>>,
    events: EngineEventBus,
    shutdown_tx: broadcast::Sender<()>,
}

impl UniSyncEngine {
    /// Boots the complete UniSync engine: loads/creates identity via OS vault, opens SQLCipher DB
    /// & encrypted blob store, binds QUIC mTLS + optional mDNS/iroh, and launches background tasks.
    pub async fn start(mut config: EngineConfig) -> Result<Arc<Self>, EngineError> {
        std::fs::create_dir_all(&config.data_dir)?;
        let identity = match &config.secret_vault {
            Some(vault) => DeviceIdentity::load_or_create_with_vault(vault.as_ref())?,
            None => {
                let vault = PlatformSecretVault::new(config.data_dir.join("identity.vault"));
                vault.load_or_create_identity()?
            }
        };
        let device_id = identity.device_id();

        let storage = Arc::new(Storage::open(
            config.data_dir.join("unisync.db"),
            identity.db_master_key(),
        )?);
        storage.set_media_capture_budget(config.max_storage_bytes);
        let blob_store =
            BlobStore::new(config.data_dir.join("blobs"), *identity.blob_master_key())?
                .with_ref_threshold(config.local_ref_threshold_bytes);

        let clock = storage.restored_clock(device_id)?;
        let circle_slot: Arc<RwLock<Option<CircleManager>>> = Arc::new(RwLock::new(None));
        let team_circles: Arc<RwLock<crate::team_circle::TeamCircleRegistry>> =
            Arc::new(RwLock::new(crate::team_circle::TeamCircleRegistry::new()));
        let spaces_runtime = Arc::new(spaces::SpacesRuntime::load_or_init(&storage)?);
        let initial_allowed_spaces = spaces_runtime
            .state
            .read()
            .expect("spaces lock")
            .device_roles
            .get(&device_id.to_hex())
            .copied()
            .unwrap_or(DeviceSpaceRole::Dual)
            .to_mask();

        // Bind Tier 1 & Tier 2 direct QUIC TLS 1.3 mTLS transport with Personal/Team firewall
        let quic = match QuicTransport::bind_with_teams(
            config.bind_addr,
            identity.clone(),
            circle_slot.clone(),
            team_circles.clone(),
        ) {
            Ok(q) => Arc::new(q),
            Err(_) if config.bind_addr.port() != 0 => {
                let fallback = SocketAddr::new(config.bind_addr.ip(), 0);
                Arc::new(QuicTransport::bind_with_teams(
                    fallback,
                    identity.clone(),
                    circle_slot.clone(),
                    team_circles.clone(),
                )?)
            }
            Err(e) => return Err(e.into()),
        };

        // Optional Tier 3 iroh P2P QUIC transport
        #[cfg(feature = "iroh-transport")]
        let iroh = if config.enable_iroh {
            match IrohTransport::bind(&identity).await {
                Ok(ep) => Some(Arc::new(ep)),
                Err(err) => {
                    warn!("iroh P2P bind failed (continuing with LAN/VPN QUIC): {err}");
                    None
                }
            }
        } else {
            None
        };

        let iroh_node_id = {
            #[cfg(feature = "iroh-transport")]
            {
                iroh.as_ref().map(|i| i.node_id_string())
            }
            #[cfg(not(feature = "iroh-transport"))]
            {
                None::<String>
            }
        };

        // Reconcile local device name persistence across restarts and upgrades:
        // - If the caller restarted with the same default config name after a runtime rename,
        //   preserve the persisted runtime rename.
        // - If the caller explicitly changed config.device_name (e.g. OS prefs edited before start
        //   or upgrading from an earlier version whose prefs diverged from circle_state), adopt it
        //   and sign an UpdateProfile epoch so paired peers immediately learn the new name on sync.
        let existing_snapshot = storage.load_circle_snapshot()?;
        let existing_circle = match existing_snapshot {
            Some(snap) => Some(CircleManager::from_verified_snapshot(snap)?),
            None => None,
        };
        let cfg_name = validate_device_name(&config.device_name).ok();
        let persisted_name = storage
            .read_config(LOCAL_DEVICE_NAME_KEY)?
            .and_then(|s| validate_device_name(&s).ok());
        let last_cfg_name = storage
            .read_config(LAST_CONFIG_DEVICE_NAME_KEY)?
            .and_then(|s| validate_device_name(&s).ok());
        let circle_member_name = existing_circle
            .as_ref()
            .and_then(|c| c.find_member(&device_id))
            .and_then(|m| validate_device_name(&m.device_name).ok());
        let effective_name = match (&cfg_name, &last_cfg_name, &persisted_name) {
            (Some(cfg_n), Some(last_n), Some(saved_n)) if cfg_n == last_n => saved_n.clone(),
            (Some(cfg_n), _, _) => cfg_n.clone(),
            (None, _, Some(saved_n)) => saved_n.clone(),
            (None, _, None) => circle_member_name.unwrap_or_else(|| "UniSync Device".to_string()),
        };
        config.device_name = effective_name.clone();
        if let Some(ref cfg_n) = cfg_name {
            let _ = storage.write_config(LAST_CONFIG_DEVICE_NAME_KEY, cfg_n);
        }
        let _ = storage.write_config(LOCAL_DEVICE_NAME_KEY, &effective_name);
        let team_runtime = Arc::new(team::TeamRuntime::load_or_init(
            &storage,
            &identity,
            &config,
            &team_circles,
        )?);

        // Load existing circle from SQLCipher (reconciling local device_name / allowed_spaces if needed)
        // or found a fresh circle (epoch 0).
        let connectivity = Connectivity::default();
        let circle_mgr = match existing_circle {
            Some(mut mgr) => {
                let needs_profile_sync = mgr.find_member(&device_id).is_some_and(|m| {
                    m.device_name != effective_name || m.allowed_spaces != initial_allowed_spaces
                });
                if needs_profile_sync {
                    let prof = build_local_profile(
                        &identity,
                        &config,
                        quic.local_addr(),
                        iroh_node_id.clone(),
                        initial_allowed_spaces,
                    );
                    if mgr.current_epoch() == 0 && mgr.active_members().len() == 1 {
                        let fresh = CircleManager::create(&identity, prof)?;
                        storage.save_circle_snapshot(fresh.snapshot())?;
                        mgr = fresh;
                    } else if mgr.is_active_member(&device_id) {
                        let mut next = mgr.clone();
                        if connectivity
                            .validate_profile(&storage, &mgr, device_id, &prof)
                            .is_ok()
                            && next.update_profile(&identity, prof).is_ok()
                            && storage.save_circle_snapshot(next.snapshot()).is_ok()
                        {
                            mgr = next;
                        }
                    }
                }
                mgr
            }
            None => {
                let prof = build_local_profile(
                    &identity,
                    &config,
                    quic.local_addr(),
                    iroh_node_id.clone(),
                    initial_allowed_spaces,
                );
                let created = CircleManager::create(&identity, prof)?;
                storage.save_circle_snapshot(created.snapshot())?;
                created
            }
        };
        *circle_slot.write().expect("circle lock") = Some(circle_mgr);

        let pairing_failures = storage
            .read_config(PAIRING_FAILURES_KEY)?
            .and_then(|count| count.parse().ok())
            .unwrap_or(0);
        let relay = config
            .relay_url
            .as_ref()
            .map(|u| RelayClient::new(u.clone(), config.relay_token.clone()));

        let events = EngineEventBus::new(8192);
        let (shutdown_tx, _) = broadcast::channel(8);

        let journal = crate::storage::transfers::TransferJournal::new(
            storage.clone(),
            &identity,
            circle_slot.clone(),
        )?;
        let transfers = Arc::new(FileTransferStore::open(
            config.download_dir.clone(),
            config.auto_accept_file_transfers,
            journal,
        )?);

        let mut materialized_guard = MaterializedClipboardGuard::default();
        materialized_guard.register_staging_root(&config.data_dir.join("staging"));
        materialized_guard.register_staging_root(&config.data_dir.join("clipboard-downloads"));
        let otp_config = load_otp_config_file(&config.data_dir);

        let engine = Arc::new(Self {
            boot_id: Uuid::new_v4(),
            runtime: tokio::runtime::Handle::current(),
            config: RwLock::new(config.clone()),
            identity,
            clock,
            storage,
            blob_store,
            blob_lifecycle: Default::default(),
            attachment_resumes: Default::default(),
            circle: circle_slot,
            team_circles,
            team_runtime,
            spaces_runtime,
            quic,
            #[cfg(feature = "iroh-transport")]
            iroh: RwLock::new(iroh),
            mdns: Mutex::new(None),
            relay: RwLock::new(relay),
            pairing_guard: Mutex::new(PairingGuard::with_failures(pairing_failures)),
            pending_pairing: Mutex::new(None),
            pairing_sessions: Mutex::new(AcceptorSessionTable::new()),
            pre_approved_sessions: Mutex::new(HashMap::new()),
            nearby_pairing: NearbyPairing::default(),
            reconcile_inflight: Mutex::new(HashSet::new()),
            peer_links: Arc::new(AsyncRwLock::new(HashMap::new())),
            connectivity,
            replica_pages: Mutex::new(HashMap::new()),
            idle_replica_scans: Default::default(),
            delete_notice_scans: Default::default(),
            replica_hello_cache: Mutex::new(HashMap::new()),
            replica_wake: Notify::new(),
            live_sends: Mutex::new(HashMap::new()),
            mailbox_wake: Arc::new(Notify::new()),
            legacy_replica_peers: Mutex::new(HashSet::new()),
            clipboard_downloads: clipboard_download::ClipboardDownloads::default(),
            remote_control: remote_control::RemoteControl::default(),
            transfers,
            materialized_clipboard: Mutex::new(materialized_guard),
            revision_capable_peers: Mutex::new(HashSet::new()),
            otp_config: RwLock::new(otp_config),
            imap_watcher: Mutex::new(None),
            events,
            shutdown_tx,
        });

        // Upgrade a revoked legacy profile before any service can offer it to a peer.
        engine.separate_legacy_team_profile()?;
        engine.start_connectivity();
        engine.start_team_mdns();
        if config.enable_clipboard_download_worker {
            engine.start_clipboard_download_worker();
        }

        // Spawn direct QUIC incoming accept loop
        {
            let eng = engine.clone();
            let mut stop = eng.shutdown_tx.subscribe();
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = stop.recv() => break,
                        incoming = eng.quic.endpoint().accept() => {
                            let Some(incoming) = incoming else { break; };
                            let eng2 = eng.clone();
                            tokio::spawn(async move {
                                match incoming.await {
                                    Ok(conn) => eng2.handle_incoming_quic_connection(conn).await,
                                    Err(e) => warn!("incoming QUIC handshake rejected: {e}"),
                                }
                            });
                        }
                    }
                }
            });
        }

        engine.reconnect_teams_after_port_change();

        // Spawn durable background task & GC worker
        {
            let eng = engine.clone();
            let mut stop = eng.shutdown_tx.subscribe();
            // The interval's first tick is immediate, but its worker can start after
            // a settings change. Don't apply a stricter policy retroactively
            // or disregard a more generous limit the user just selected.
            let mut startup_policy = Some((config.media_ttl_ms, config.max_storage_bytes));
            tokio::spawn(async move {
                let mut task_tick = tokio::time::interval(std::time::Duration::from_secs(2));
                let mut gc_tick = tokio::time::interval(std::time::Duration::from_secs(300));
                loop {
                    tokio::select! {
                        _ = stop.recv() => break,
                        _ = task_tick.tick() => {
                            if let Err(error) = eng.process_due_tasks().await {
                                warn!(%error, "clipboard background tasks failed");
                            }
                            eng.flush_all_queued_team_dispatches().await;
                        }
                        _ = gc_tick.tick() => {
                            let gc_eng = eng.clone();
                            let initial = startup_policy.take();
                            let result = tokio::task::spawn_blocking(move || match initial {
                                Some((ttl, limit)) => {
                                    let (live_ttl, live_limit) = gc_eng.gc_policy();
                                    gc_eng.run_gc_with_policy(ttl.max(live_ttl), limit.max(live_limit))
                                }
                                None => gc_eng.run_gc(),
                            }).await;
                            match result {
                                Ok(Ok(_)) => {}
                                Ok(Err(error)) => warn!(%error, "clipboard retention failed"),
                                Err(error) => warn!(%error, "clipboard retention worker failed"),
                            }
                        }
                    }
                }
            });
        }

        {
            let eng = engine.clone();
            let mut stop = eng.shutdown_tx.subscribe();
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(std::time::Duration::from_secs(2));
                loop {
                    tokio::select! {
                        _ = stop.recv() => break,
                        _ = tick.tick() => eng.deliver_replica_pages().await,
                        _ = eng.replica_wake.notified() => eng.deliver_replica_pages().await,
                    }
                }
            });
        }
        {
            let eng = engine.clone();
            let mut stop = eng.shutdown_tx.subscribe();
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(std::time::Duration::from_secs(5));
                loop {
                    tokio::select! {
                        _ = stop.recv() => break,
                        _ = tick.tick() => eng.exchange_mailboxes().await,
                        _ = eng.mailbox_wake.notified() => eng.exchange_mailboxes().await,
                    }
                }
            });
        }

        // Lightweight background ephemeral item & OTP expiry sweep (every 5 seconds)
        {
            let eng = engine.clone();
            let mut stop = eng.shutdown_tx.subscribe();
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(std::time::Duration::from_secs(5));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                let mut last_transfer_prune = Instant::now();
                loop {
                    tokio::select! {
                        _ = stop.recv() => break,
                        _ = tick.tick() => {
                            let prune_transfers = last_transfer_prune.elapsed().as_secs() >= 3600;
                            if prune_transfers {
                                last_transfer_prune = Instant::now();
                            }
                            let sweep_eng = eng.clone();
                            let result = tokio::task::spawn_blocking(move || {
                                if let Err(error) = sweep_eng.purge_expired_items() {
                                    warn!(%error, "clipboard expiry failed");
                                }
                                sweep_eng.purge_expired_bridges();
                                sweep_eng.purge_expired_team_state();
                                sweep_eng.transfers.flush_failed_receipts();
                                if prune_transfers {
                                    sweep_eng.transfers.prune_expired_incoming();
                                }
                            })
                            .await;
                            if let Err(error) = result {
                                warn!(%error, "clipboard expiry worker failed");
                            }
                        }
                    }
                }
            });
        }

        info!(
            "UniSyncEngine started: device_id={}, quic={}",
            engine.device_id(),
            engine.quic.local_addr()
        );
        Ok(engine)
    }

    pub fn device_id(&self) -> DeviceId {
        self.identity.device_id()
    }

    pub fn local_quic_addr(&self) -> SocketAddr {
        self.quic.local_addr()
    }

    pub fn iroh_node_id(&self) -> Option<String> {
        #[cfg(feature = "iroh-transport")]
        {
            self.iroh.read().expect("iroh lock").as_ref().map(|i| i.node_id_string())
        }
        #[cfg(not(feature = "iroh-transport"))]
        {
            None
        }
    }

    pub fn local_profile(&self) -> DeviceProfile {
        let cfg = self.config.read().expect("cfg lock");
        build_local_profile(
            &self.identity,
            &cfg,
            self.quic.local_addr(),
            self.iroh_node_id(),
            self.local_allowed_spaces(),
        )
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.events.subscribe()
    }

    /// Starts at the next urgent arrival. A paused receiver replays retained arrivals in
    /// order and reports a gap as `broadcast::error::RecvError::Lagged`.
    pub fn subscribe_urgent(&self) -> UrgentEventStream {
        self.events.subscribe_urgent(&self.storage, &self.runtime)
    }

    /// Prioritizes urgent arrivals over background updates. Each lane reports its own
    /// retention gaps so consumers can reconcile snapshots without replaying history as live.
    pub fn subscribe_reliable(&self) -> ReliableEventStream {
        self.events.subscribe_reliable(&self.storage, &self.runtime)
    }

    pub fn storage(&self) -> &Storage {
        &self.storage
    }

    pub fn blob_store(&self) -> &BlobStore {
        &self.blob_store
    }

    pub fn circle_snapshot(&self) -> Option<unisync_protocol::CircleSnapshot> {
        self.circle
            .read()
            .expect("circle lock")
            .as_ref()
            .map(|c| c.snapshot().clone())
    }

    pub fn active_members(&self) -> Vec<DeviceProfile> {
        self.circle
            .read()
            .expect("circle lock")
            .as_ref()
            .map(|c| c.active_members().to_vec())
            .unwrap_or_default()
    }

    pub async fn connected_peers(&self) -> Vec<(DeviceId, TransportTier)> {
        self.peer_links
            .read()
            .await
            .values()
            .filter(|link| !link.is_closed())
            .map(|l| (l.device_id, l.tier))
            .collect()
    }

    pub fn privacy_config(&self) -> PrivacyPolicyConfig {
        self.config.read().expect("cfg lock").privacy.clone()
    }

    pub fn update_privacy_config(&self, privacy: PrivacyPolicyConfig) {
        self.config.write().expect("cfg lock").privacy = privacy;
    }

    pub fn checkpoint_wal(&self) -> Result<(), EngineError> {
        Ok(self.storage.checkpoint_wal()?)
    }

    pub fn update_device_name(&self, device_name: String) {
        let _ = self.try_update_device_name(device_name);
    }

    /// Validates, persists, signs into the Device Circle, re-advertises over mDNS, and
    /// immediately broadcasts the local device rename to all connected Circle peers.
    ///
    /// Safe to call from any thread (including non-Tokio JNI / C-FFI threads): peer broadcasts
    /// are always spawned onto the engine's owning Tokio runtime.
    pub fn try_update_device_name(&self, device_name: String) -> Result<String, EngineError> {
        let (clean, _broadcast_task) = self.apply_local_device_name(device_name)?;
        Ok(clean)
    }

    /// Async counterpart to [`Self::try_update_device_name`] that also flushes live peer delivery
    /// (bounded to 1.5 s) before returning so short-lived callers (e.g. mobile FFI / Desktop)
    /// deliver the signed rename epoch before control returns.
    pub async fn update_device_name_async(
        &self,
        device_name: String,
    ) -> Result<String, EngineError> {
        let (clean, broadcast_task) = self.apply_local_device_name(device_name)?;
        if let Some(handle) = broadcast_task {
            let _ = tokio::time::timeout(std::time::Duration::from_millis(1500), handle).await;
        }
        Ok(clean)
    }

    fn apply_local_device_name(
        &self,
        device_name: String,
    ) -> Result<(String, Option<tokio::task::JoinHandle<()>>), EngineError> {
        let clean = validate_device_name(&device_name)?;
        let prev_name = self.config.read().expect("cfg lock").device_name.clone();
        let self_id = self.device_id();
        let circle_already_matches = self
            .circle
            .read()
            .expect("circle lock")
            .as_ref()
            .and_then(|c| c.find_member(&self_id))
            .is_some_and(|m| m.device_name == clean);

        self.storage.write_config(LOCAL_DEVICE_NAME_KEY, &clean)?;
        if prev_name == clean && circle_already_matches {
            return Ok((clean, None));
        }

        self.config.write().expect("cfg lock").device_name = clean.clone();
        struct LocalRenameOutcome {
            epoch: Option<CircleEpoch>,
            circle_id: CircleId,
            epoch_num: u64,
            member_count: usize,
        }

        let update_result: Result<Option<LocalRenameOutcome>, EngineError> = (|| {
            let mut guard = self.circle.write().expect("circle lock");
            let prof = self.local_profile();
            match guard.as_mut() {
                Some(c) if c.current_epoch() == 0 && c.active_members().len() == 1 => {
                    let fresh = CircleManager::create(&self.identity, prof)?;
                    self.storage.save_circle_snapshot(fresh.snapshot())?;
                    let info = LocalRenameOutcome {
                        epoch: None,
                        circle_id: fresh.circle_id(),
                        epoch_num: fresh.current_epoch(),
                        member_count: fresh.active_members().len(),
                    };
                    *c = fresh;
                    Ok(Some(info))
                }
                Some(c) if c.is_active_member(&self_id) => {
                    let mut next = c.clone();
                    self.connectivity
                        .validate_profile(&self.storage, c, self_id, &prof)
                        .map_err(EngineError::State)?;
                    let ep = next.update_profile(&self.identity, prof)?;
                    self.storage.save_circle_snapshot(next.snapshot())?;
                    let info = LocalRenameOutcome {
                        epoch: Some(ep),
                        circle_id: next.circle_id(),
                        epoch_num: next.current_epoch(),
                        member_count: next.active_members().len(),
                    };
                    *c = next;
                    Ok(Some(info))
                }
                Some(_) | None => Ok(None),
            }
        })();

        let update_event = match update_result {
            Ok(ev) => ev,
            Err(err) => {
                let _ = self.storage.write_config(LOCAL_DEVICE_NAME_KEY, &prev_name);
                self.config.write().expect("cfg lock").device_name = prev_name;
                return Err(err);
            }
        };

        let mut broadcast_handle = None;
        if let Some(LocalRenameOutcome {
            epoch: epoch_opt,
            circle_id,
            epoch_num,
            member_count,
        }) = update_event
        {
            let _ = self.events.send(EngineEvent::CircleUpdated {
                circle_id,
                epoch: epoch_num,
                member_count,
            });
            if let Some(epoch) = epoch_opt {
                let peer_links = self.peer_links.clone();
                let msg = WireMessage::CircleUpdate(epoch);
                let handle = self.runtime.spawn(async move {
                    let links: Vec<ActivePeerLink> = peer_links
                        .read()
                        .await
                        .values()
                        .filter(|link| !link.is_closed())
                        .cloned()
                        .collect();
                    if links.is_empty() {
                        return;
                    }
                    let mut tasks = tokio::task::JoinSet::new();
                    for link in links {
                        let msg = msg.clone();
                        tasks.spawn(async move {
                            let _ = send_via_link_static(&link, &msg).await;
                        });
                    }
                    while tasks.join_next().await.is_some() {}
                });
                broadcast_handle = Some(handle);
                self.mailbox_wake.notify_one();
            }
        }
        self.refresh_mdns_advertisement();
        Ok((clean, broadcast_handle))
    }

    pub fn configure_relay(&self, url: Option<String>, token: Option<String>) {
        let mut cfg = self.config.write().expect("cfg lock");
        cfg.relay_url = url.clone();
        cfg.relay_token = token.clone();
        *self.relay.write().expect("relay lock") = url.map(|u| RelayClient::new(u, token));
    }

    pub fn set_transfer_config(&self, auto_accept_from_circle: bool, download_dir: Option<PathBuf>) {
        {
            let mut cfg = self.config.write().expect("cfg lock");
            cfg.auto_accept_file_transfers = auto_accept_from_circle;
            if let Some(ref dir) = download_dir {
                cfg.download_dir = dir.clone();
            }
        }
        self.transfers
            .configure(auto_accept_from_circle, download_dir);
    }

    pub fn set_url_previews_enabled(&self, enabled: bool) {
        self.config.write().expect("cfg lock").url_previews_enabled = enabled;
    }

    pub fn storage_directories(&self) -> (PathBuf, PathBuf) {
        let cfg = self.config.read().expect("cfg lock");
        (cfg.data_dir.clone(), cfg.download_dir.clone())
    }

    pub fn set_retention_policy(&self, media_ttl_ms: u64, max_storage_bytes: u64) {
        let mut cfg = self.config.write().expect("cfg lock");
        let increased = max_storage_bytes > cfg.max_storage_bytes;
        cfg.media_ttl_ms = media_ttl_ms;
        cfg.max_storage_bytes = max_storage_bytes;
        self.storage.set_media_capture_budget(max_storage_bytes);
        drop(cfg);
        if increased {
            self.clipboard_policy_changed();
        }
    }

    fn resolve_transfer_snapshot(&self, mut snap: TransferSnapshot) -> TransferSnapshot {
        if let Some(name) = self
            .circle
            .read()
            .expect("circle lock")
            .as_ref()
            .and_then(|c| c.find_member(&snap.peer_device_id))
            .map(|m| m.device_name.clone())
            .filter(|n| !n.trim().is_empty())
        {
            snap.peer_device_name = name;
        }
        snap
    }

    fn emit_transfer_updated(&self, snap: TransferSnapshot) {
        let _ = self
            .events
            .send(EngineEvent::FileTransferUpdated(self.resolve_transfer_snapshot(snap)));
    }

    pub fn list_transfers(&self) -> Vec<TransferSnapshot> {
        let names: HashMap<DeviceId, String> = self
            .active_members()
            .into_iter()
            .filter(|m| !m.device_name.trim().is_empty())
            .map(|m| (m.device_id, m.device_name))
            .collect();
        self.transfers
            .list_snapshots()
            .into_iter()
            .map(|mut snap| {
                if let Some(name) = names.get(&snap.peer_device_id) {
                    snap.peer_device_name = name.clone();
                }
                snap
            })
            .collect()
    }

    pub fn get_transfer(&self, transfer_id: Uuid) -> Option<TransferSnapshot> {
        self.transfers
            .get_snapshot(transfer_id)
            .map(|snap| self.resolve_transfer_snapshot(snap))
    }

    /// An accepted outgoing transfer can resume on reconnect even after a network failure.
    pub fn transfer_needs_sources(&self, id: Uuid) -> bool {
        self.transfers.needs_outgoing_sources(id)
    }

    /// Look up an outstanding original-file send for this clip and recipient.
    pub fn pending_clip_transfer(&self, peer: DeviceId, item: Uuid) -> Option<TransferSnapshot> {
        self.transfers.pending_clip_transfer(peer, item)
    }

    /// Staging directories still referenced by outgoing file transfers.
    pub fn retained_transfer_stages(&self, root: &Path) -> std::io::Result<HashSet<PathBuf>> {
        self.transfers.retained_stages(root)
    }

    /// IDs actually retired while holding the transfer lock, including transfers
    /// that finished between the confirmation prompt and the clear operation.
    pub fn clear_finished_transfers(&self) -> Vec<Uuid> {
        self.transfers.clear_finished()
    }

    /// Shuts down mDNS, QUIC, and background workers gracefully.
    #[cfg(feature = "iroh-transport")]
    fn close_iroh_transport(&self, transport: Arc<IrohTransport>) {
        // Always spawn the actual `Endpoint::close()` on the engine runtime so it is never
        // cancelled mid-flight if a caller's bounded wait expires or on a `CurrentThread` runtime.
        let close_task = self.runtime.spawn(async move {
            transport.endpoint().close().await;
        });
        if self.runtime.runtime_flavor() != tokio::runtime::RuntimeFlavor::MultiThread {
            // `Handle::block_on` does not drive a `CurrentThread` runtime's I/O or timer driver;
            // the spawned task will close the endpoint as soon as the owning runtime polls.
            drop(close_task);
            return;
        }
        match tokio::runtime::Handle::try_current() {
            Err(_) => {
                // Non-Tokio caller (e.g. Tauri UI thread or FFI) targeting a MultiThread engine
                // runtime: wait cleanly so `Endpoint::close()` completes before process exit.
                self.runtime.block_on(async move {
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(3), close_task)
                        .await;
                });
            }
            Ok(handle)
                if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread =>
            {
                tokio::task::block_in_place(|| {
                    self.runtime.block_on(async move {
                        let _ =
                            tokio::time::timeout(std::time::Duration::from_secs(3), close_task)
                                .await;
                    });
                });
            }
            Ok(_) => {
                // Do not block a foreign `CurrentThread` runtime; `close_task` is already spawned.
                drop(close_task);
            }
        }
    }

    pub fn shutdown(&self) {
        self.stop_imap_watcher();
        self.transfers.stop();
        self.shutdown_team_runtime();
        self.connectivity.stopped.store(true, Ordering::Release);
        let _ = self.shutdown_tx.send(());
        #[cfg(feature = "iroh-transport")]
        {
            // Endpoint shutdown can wait on workers which still need the transport lock.
            let transport = self.iroh.write().expect("iroh lock").take();
            if let Some(transport) = transport {
                self.close_iroh_transport(transport);
            }
        }
        if let Some(mdns) = self.mdns.lock().expect("mdns lock").take() {
            mdns.shutdown();
        }
        self.quic.endpoint().close(0u32.into(), b"shutdown");
        self.flush_team_receipts_on_shutdown();
        let _ = self.storage.checkpoint_wal();
    }

    // -------------------------------------------------------------------------
    // Pairing (SPAKE2 with encrypted handshake & Signed Device Circle)
    // -------------------------------------------------------------------------

    /// Shows a 6-digit PIN or QR code. A device that uses it appears in
    /// [`Self::nearby_pairing_prompt`] and joins only after
    /// [`Self::respond_to_nearby_pairing`] approves it. Apps should use this.
    pub fn offer_pairing(
        &self,
        mode: PairingMode,
        ttl_secs: u64,
    ) -> Result<ActivePairingOffer, EngineError> {
        self.arm_pairing(mode, ttl_secs, true)
    }

    /// Like [`Self::offer_pairing`], but whoever has the code joins without a question. Only for
    /// unattended use where the caller controls who receives the code.
    pub fn start_pairing_acceptor(
        &self,
        mode: PairingMode,
        ttl_secs: u64,
    ) -> Result<ActivePairingOffer, EngineError> {
        self.arm_pairing(mode, ttl_secs, false)
    }

    fn arm_pairing(
        &self,
        mode: PairingMode,
        ttl_secs: u64,
        ask_first: bool,
    ) -> Result<ActivePairingOffer, EngineError> {
        let now = now_unix_ms();
        let expires_at_ms = now.saturating_add(ttl_secs.saturating_mul(1000));
        let (secret_bytes, pin6, qr_uri) = match mode {
            PairingMode::Pin6 => {
                let pin = generate_pin6();
                (pin.as_bytes().to_vec(), Some(pin), None)
            }
            PairingMode::QrSecret => {
                let secret = generate_qr_secret();
                let prof = self.local_profile();
                let payload = QrPairingPayload {
                    protocol_version: PROTOCOL_VERSION,
                    device_id: prof.device_id,
                    device_name: prof.device_name,
                    iroh_node_id: prof.iroh_node_id,
                    endpoints: prof.endpoints,
                    pake_secret: secret,
                    expires_at_ms,
                };
                let uri = payload.to_uri()?;
                (secret.to_vec(), None, Some(uri))
            }
        };

        {
            // Under one sessions lock, so no request can use the replaced code meanwhile.
            let mut table = self.pairing_sessions.lock().expect("pairing sessions lock");
            let mut guard = self.pairing_guard.lock().expect("guard lock");
            table.prune_with_guard(now, &mut guard);
            table.record_uncommitted_attempts(&mut guard);
            self.save_pairing_failures(&guard);
            guard.issue_new_credential()?;
            *self.pending_pairing.lock().expect("pairing lock") = Some(PendingAcceptorSecret {
                ask_first,
                mode,
                secret_bytes,
                expires_at_ms,
                sessions: Vec::new(),
            });
            self.nearby_pairing.forget_join_codes(None);
        }

        Ok(ActivePairingOffer {
            mode,
            pin6,
            qr_uri,
            expires_at_ms,
        })
    }

    /// Disarms the currently armed pairing credential (optionally only if it matches `mode`)
    /// so no new pairing intents are accepted while the PIN/QR view is inactive.
    /// Already-started SPAKE2 handshakes in `pairing_sessions` and active nearby-pairing
    /// approvals remain intact so outstanding handshakes can finish cleanly. A device that was
    /// told to join again needs a new code.
    pub fn cancel_pairing_acceptor(&self, mode: Option<PairingMode>) {
        let _table = self.pairing_sessions.lock().expect("pairing sessions lock");
        self.nearby_pairing.forget_join_codes(mode);
        let mut pending = self.pending_pairing.lock().expect("pairing lock");
        if mode.is_none() || pending.as_ref().is_some_and(|p| Some(p.mode) == mode) {
            *pending = None;
        }
    }

    pub fn reset_pairing_lockout(&self) {
        let mut guard = self.pairing_guard.lock().expect("guard lock");
        guard.reset_lockout_locally();
        self.save_pairing_failures(&guard);
    }

    fn save_pairing_failures(&self, guard: &PairingGuard) {
        let value = guard.failures().to_string();
        let saved = self.storage.read_config(PAIRING_FAILURES_KEY).ok().flatten();
        if saved.as_deref().unwrap_or("0") != value {
            if let Err(error) = self.storage.write_config(PAIRING_FAILURES_KEY, &value) {
                warn!("could not save the pairing attempt count: {error}");
            }
        }
    }

    /// Other devices this one would leave by joining a different Circle.
    pub fn other_circle_members(&self) -> usize {
        self.active_members().len().saturating_sub(1)
    }

    /// What joining would do, to show before the user decides. `uri` is the pairing link, or `None`
    /// for a PIN. Nothing is contacted.
    pub fn pairing_join_details(
        &self,
        uri: Option<&str>,
    ) -> Result<PairingJoinDetails, EngineError> {
        let payload = uri.map(QrPairingPayload::from_uri).transpose()?;
        let guard = self.circle.read().expect("circle lock");
        let other_circle_members = guard
            .as_ref()
            .map_or(0, |c| c.active_members().len().saturating_sub(1));
        let same_circle = payload.as_ref().is_some_and(|p| {
            guard
                .as_ref()
                .is_some_and(|c| c.is_active_member(&p.device_id))
        });
        Ok(PairingJoinDetails {
            device_name: payload
                .as_ref()
                .and_then(|p| p.display_name().map(str::to_owned)),
            expired: payload
                .as_ref()
                .is_some_and(|p| now_unix_ms() > p.expires_at_ms.saturating_add(60_000)),
            leaves_circle: other_circle_members > 0 && !same_circle,
            other_circle_members,
            circle: membership_tag(guard.as_ref()),
        })
    }

    /// Fixes which Circle the user agreed to change.
    fn bind_consent(&self, mut consent: JoinConsent) -> JoinConsent {
        consent.circle.get_or_insert_with(|| {
            membership_tag(self.circle.read().expect("circle lock").as_ref())
        });
        consent
    }

    /// Refuses to change a Circle the user did not agree to change.
    fn check_join_consent(
        &self,
        acceptor: DeviceId,
        consent: &JoinConsent,
    ) -> Result<(), EngineError> {
        let guard = self.circle.read().expect("circle lock");
        if consent.circle != Some(membership_tag(guard.as_ref())) {
            return Err(EngineError::CircleChanged);
        }
        let leaves_others = guard
            .as_ref()
            .is_some_and(|c| c.active_members().len() > 1 && !c.is_active_member(&acceptor));
        if leaves_others && !consent.replace_circle {
            return Err(EngineError::LeavesCircle);
        }
        Ok(())
    }

    /// Connects to a peer over QUIC `/unisync/pair/1` using a 6-digit PIN and joins its Signed
    /// Device Circle. Like every join without `replace_circle`, this fails rather than leave a
    /// Circle that has other devices.
    pub async fn pair_with_pin(
        self: &Arc<Self>,
        addr: SocketAddr,
        pin: &str,
    ) -> Result<DeviceProfile, EngineError> {
        self.run_pairing_candidates(
            PairingMode::Pin6,
            pin.as_bytes(),
            vec![PairCandidate::Direct(addr)],
            std::time::Duration::from_secs(15),
            None,
            JoinConsent::default(),
        )
        .await
    }

    /// Pairs using a direct `ip:port`, a `hostname:port` (every resolved address is tried),
    /// or a bare `iroh` NodeId. All dialable alternatives (resolved addresses, mDNS-discovered
    /// endpoints of the same device, then `fallback_iroh_node_id`) share ONE SPAKE2 session, so
    /// falling back after a partial handshake replays the same frames instead of burning the
    /// single-use PIN.
    pub async fn pair_with_pin_auto(
        self: &Arc<Self>,
        target: &str,
        pin: &str,
        fallback_iroh_node_id: Option<&str>,
    ) -> Result<DeviceProfile, EngineError> {
        self.join_with_pin(target, pin, fallback_iroh_node_id, JoinConsent::default())
            .await
    }

    /// [`Self::pair_with_pin_auto`] with the user's decision on leaving their current Circle.
    pub async fn join_with_pin(
        self: &Arc<Self>,
        target: &str,
        pin: &str,
        fallback_iroh_node_id: Option<&str>,
        consent: JoinConsent,
    ) -> Result<DeviceProfile, EngineError> {
        let consent = self.bind_consent(consent);
        let trimmed = target.trim();
        let mut seeds: Vec<SocketAddr> = Vec::new();
        let mut iroh_target = fallback_iroh_node_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if let Ok(sock) = trimmed.parse::<SocketAddr>() {
            seeds.push(sock);
        } else if let Ok(ip) = trimmed.trim_matches(['[', ']']).parse::<IpAddr>() {
            // Bare IPv4 / IPv6 address without explicit port defaults to DEFAULT_QUIC_PORT.
            seeds.push(SocketAddr::new(ip, DEFAULT_QUIC_PORT));
        } else if let Some((host, port)) = split_host_port(trimmed) {
            if let Ok(Ok(addrs)) = tokio::time::timeout(
                std::time::Duration::from_secs(3),
                tokio::net::lookup_host((host, port)),
            )
            .await
            {
                seeds.extend(addrs);
            }
            if seeds.is_empty() && iroh_target.is_none() {
                return Err(NetworkError::Quic(format!("could not resolve {trimmed}")).into());
            }
        } else {
            // Bare iroh NodeId is the primary target.
            iroh_target = Some(trimmed.to_string());
        }
        let candidates = self.build_pair_candidates(&seeds, None, iroh_target);
        if candidates.is_empty() {
            return Err(NetworkError::Quic(format!(
                "no dialable address for {trimmed} (address family not supported by local socket)"
            ))
            .into());
        }
        self.run_pairing_candidates(
            PairingMode::Pin6,
            pin.as_bytes(),
            candidates,
            std::time::Duration::from_secs(3),
            None,
            consent,
        )
        .await
    }

    /// Connects to a peer over Tier 3 `iroh` P2P QUIC `/unisync/pair/1` using its `EndpointId`
    /// and a 6-digit SPAKE2 PIN, punching through NATs and OS firewalls with zero firewall rules.
    pub async fn pair_with_iroh_pin(
        self: &Arc<Self>,
        node_id: &str,
        pin: &str,
    ) -> Result<DeviceProfile, EngineError> {
        #[cfg(feature = "iroh-transport")]
        {
            self.run_pairing_candidates(
                PairingMode::Pin6,
                pin.as_bytes(),
                vec![PairCandidate::Iroh(node_id.trim().to_string())],
                std::time::Duration::from_secs(3),
                None,
                JoinConsent::default(),
            )
            .await
        }
        #[cfg(not(feature = "iroh-transport"))]
        {
            let _ = (node_id, pin);
            Err(EngineError::State("iroh transport feature is disabled".into()))
        }
    }

    /// Parses a `unisync://pair/v1/...` QR URI, dials every dialable endpoint (filtered to
    /// address families the local socket supports, plus mDNS-discovered alternatives of the
    /// same device), falling back to Tier 3 `iroh`, all within one replay-safe SPAKE2 session.
    pub async fn pair_with_qr_uri(
        self: &Arc<Self>,
        uri: &str,
    ) -> Result<DeviceProfile, EngineError> {
        self.join_with_qr_uri(uri, JoinConsent::default()).await
    }

    /// [`Self::pair_with_qr_uri`] with the user's decision on leaving their current Circle.
    /// Fails unless the device that answers is the one named in the code.
    pub async fn join_with_qr_uri(
        self: &Arc<Self>,
        uri: &str,
        consent: JoinConsent,
    ) -> Result<DeviceProfile, EngineError> {
        let consent = self.bind_consent(consent);
        let payload = QrPairingPayload::from_uri(uri)?;
        self.check_join_consent(payload.device_id, &consent)?;
        // Allow up to 60 s of local wall-clock skew; the acceptor enforces authoritative expiry.
        if now_unix_ms() > payload.expires_at_ms.saturating_add(60_000) {
            return Err(PairingError::CredentialConsumed.into());
        }
        let seeds: Vec<SocketAddr> = payload
            .endpoints
            .iter()
            .filter_map(|ep| ep.ip.parse::<IpAddr>().ok().map(|ip| SocketAddr::new(ip, ep.port)))
            .collect();
        let candidates =
            self.build_pair_candidates(&seeds, Some(payload.device_id), payload.iroh_node_id.clone());
        if candidates.is_empty() {
            return Err(EngineError::State("no reachable endpoint in QR code".into()));
        }
        self.run_pairing_candidates(
            PairingMode::QrSecret,
            &payload.pake_secret,
            candidates,
            std::time::Duration::from_secs(3),
            Some(payload.device_id),
            consent,
        )
        .await
    }

    fn dialable(&self, addr: &SocketAddr) -> bool {
        self.quic.local_addr().is_ipv6() || addr.is_ipv4()
    }

    /// Ordered, de-duplicated, family-filtered candidate list: seeds first, then every other
    /// discovered endpoint of a device that owns a seed (or of `device`), then iroh.
    fn build_pair_candidates(
        &self,
        seeds: &[SocketAddr],
        device: Option<DeviceId>,
        iroh_node_id: Option<String>,
    ) -> Vec<PairCandidate> {
        let mut direct: Vec<SocketAddr> = seeds.to_vec();
        {
            for peer in self.discovered_peers() {
                let eps = &peer.endpoints;
                let owns_seed = eps.iter().any(|e| {
                    seeds
                        .iter()
                        .any(|s| e.port == s.port() && e.ip.parse::<IpAddr>().ok() == Some(s.ip()))
                });
                if device == Some(peer.device_id) || owns_seed {
                    for e in eps {
                        if let Ok(ip) = e.ip.parse::<IpAddr>() {
                            direct.push(SocketAddr::new(ip, e.port));
                        }
                    }
                }
            }
        }
        let mut out: Vec<PairCandidate> = Vec::new();
        for addr in direct {
            let cand = PairCandidate::Direct(addr);
            if self.dialable(&addr) && !out.contains(&cand) {
                out.push(cand);
            }
        }
        #[cfg(feature = "iroh-transport")]
        if self.iroh.read().expect("iroh lock").is_some() {
            if let Some(node) = iroh_node_id.filter(|n| !n.is_empty()) {
                out.push(PairCandidate::Iroh(node));
            }
        }
        #[cfg(not(feature = "iroh-transport"))]
        let _ = iroh_node_id;
        out
    }

    /// Runs one SPAKE2 session across `candidates`. A candidate failing on a network error moves
    /// on to the next one, replaying the identical Intent/Proof (the acceptor serves its cached
    /// Offer/Commit), so a commit lost on direct QUIC is recovered over iroh or another address
    /// without a second credential attempt. If the acceptor already engaged the credential, a
    /// second, more patient pass is made before giving up.
    async fn run_pairing_candidates(
        self: &Arc<Self>,
        mode: PairingMode,
        secret: &[u8],
        candidates: Vec<PairCandidate>,
        direct_timeout: std::time::Duration,
        expected: Option<DeviceId>,
        consent: JoinConsent,
    ) -> Result<DeviceProfile, EngineError> {
        let consent = self.bind_consent(consent);
        if consent.circle != Some(membership_tag(self.circle.read().expect("circle lock").as_ref())) {
            return Err(EngineError::CircleChanged);
        }
        let session = Mutex::new(PairingInitiatorSession::start(
            self.identity.clone(),
            self.local_profile(),
            mode,
            secret,
        ));
        let mut last_err: Option<EngineError> = None;
        for pass in 0..2u32 {
            if pass == 1 && !session.lock().expect("pairing session lock").credential_engaged() {
                break;
            }
            for cand in &candidates {
                let limit = match cand {
                    PairCandidate::Direct(_) if pass == 0 => direct_timeout,
                    PairCandidate::Direct(_) => direct_timeout.max(std::time::Duration::from_secs(10)),
                    PairCandidate::Iroh(_) if pass == 0 => std::time::Duration::from_secs(20),
                    PairCandidate::Iroh(_) => std::time::Duration::from_secs(30),
                };
                match self
                    .attempt_pairing_candidate(&session, cand, limit, expected, &consent)
                    .await
                {
                    Ok((joined, peer)) => {
                        return self
                            .finalize_pairing_join(joined, peer, cand, &consent)
                            .await;
                    }
                    Err(e) if is_retryable_pairing_error(&e) => {
                        debug!("pairing via {cand:?} failed, trying next route: {e}");
                        last_err = Some(e);
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        Err(last_err.unwrap_or_else(|| EngineError::State("no pairing route available".into())))
    }

    async fn attempt_pairing_candidate(
        self: &Arc<Self>,
        session: &Mutex<PairingInitiatorSession>,
        cand: &PairCandidate,
        limit: std::time::Duration,
        expected: Option<DeviceId>,
        consent: &JoinConsent,
    ) -> Result<(CircleManager, DeviceProfile), EngineError> {
        // `limit` covers reaching the device. Its user then gets time to approve.
        let (mut send, mut recv, _conn) = tokio::time::timeout(
            limit,
            self.prove_pairing_secret(session, cand, expected, consent),
        )
        .await
        .map_err(|_| NetworkError::Quic(format!("pairing via {cand:?} timed out")))??;
        let reply = tokio::time::timeout(PAIRING_COMMIT_TIMEOUT, recv.read_reply())
            .await
            .map_err(|_| {
                NetworkError::Quic("the other device did not approve pairing in time".into())
            })??;
        let commit = match reply {
            Some(WireMessage::Pairing(PairingMessage::Commit(c))) => c,
            Some(WireMessage::Pairing(PairingMessage::Cancel(c))) => {
                return Err(PairingError::Rejected(readable_peer_reason(&c.reason)).into());
            }
            Some(_) => return Err(PairingError::Spake2("unexpected response to Proof".into()).into()),
            None => return Err(NetworkError::Quic("pairing stream closed before Commit".into()).into()),
        };
        send.finish().await;
        let joined = session
            .lock()
            .expect("pairing session lock")
            .handle_commit(&commit)?;
        Ok(joined)
    }

    /// Connects over `cand` and completes the handshake up to this device's proof.
    async fn prove_pairing_secret(
        self: &Arc<Self>,
        session: &Mutex<PairingInitiatorSession>,
        cand: &PairCandidate,
        expected: Option<DeviceId>,
        consent: &JoinConsent,
    ) -> Result<(PeerSendStream, PeerRecvStream, Box<dyn std::any::Any + Send>), EngineError> {
        // Keep the connection alive for the lifetime of the attempt.
        let (mut send, mut recv, conn): (PeerSendStream, PeerRecvStream, Box<dyn std::any::Any + Send>) =
            match cand {
                PairCandidate::Direct(addr) => {
                    let conn = self.quic.connect_for_pairing(*addr).await?;
                    let (s, r) = conn
                        .open_bi()
                        .await
                        .map_err(|e| NetworkError::Quic(e.to_string()))?;
                    (PeerSendStream::Quic(s), PeerRecvStream::Quic(r), Box::new(conn))
                }
                #[cfg(feature = "iroh-transport")]
                PairCandidate::Iroh(node_id) => {
                    let iroh = self
                        .iroh.read().expect("iroh lock").clone()
                        .ok_or_else(|| EngineError::State("iroh P2P transport is not enabled".into()))?;
                    let conn = iroh.connect_for_pairing(node_id).await?;
                    let (s, r) = conn
                        .open_bi()
                        .await
                        .map_err(|e| NetworkError::Quic(e.to_string()))?;
                    (PeerSendStream::Iroh(s), PeerRecvStream::Iroh(r), Box::new(conn))
                }
                #[cfg(not(feature = "iroh-transport"))]
                PairCandidate::Iroh(_) => {
                    return Err(EngineError::State("iroh transport feature is disabled".into()))
                }
            };

        let intent = session.lock().expect("pairing session lock").intent().clone();
        send.write_wire(&WireMessage::Pairing(PairingMessage::Intent(intent)))
            .await?;
        let offer = match recv.read_wire_within(MAX_UNPAIRED_FRAME_SIZE).await? {
            Some(WireMessage::Pairing(PairingMessage::Offer(o))) => o,
            Some(WireMessage::Pairing(PairingMessage::Cancel(c))) => {
                return Err(PairingError::Rejected(readable_peer_reason(&c.reason)).into());
            }
            Some(_) => return Err(PairingError::Spake2("unexpected response to Intent".into()).into()),
            None => return Err(NetworkError::Quic("pairing stream closed before Offer".into()).into()),
        };
        if expected.is_some_and(|device| device != offer.acceptor_device_id) {
            return Err(PairingError::IdentityMismatch(
                "a different device answered than the one in the pairing code".into(),
            )
            .into());
        }
        let proof = session
            .lock()
            .expect("pairing session lock")
            .handle_offer(&offer)?;
        self.check_join_consent(offer.acceptor_device_id, consent)?;
        send.write_wire(&WireMessage::Pairing(PairingMessage::Proof(proof)))
            .await?;
        Ok((send, recv, conn))
    }

    /// Durably persists the joined circle BEFORE installing it, revokes every live session the
    /// new circle does not authorize (prior-circle peers), then opens the trusted session.
    async fn finalize_pairing_join(
        self: &Arc<Self>,
        joined: CircleManager,
        peer_profile: DeviceProfile,
        via: &PairCandidate,
        consent: &JoinConsent,
    ) -> Result<DeviceProfile, EngineError> {
        let circle_id = joined.circle_id();
        let epoch = joined.current_epoch();
        let member_count = joined.active_members().len();
        {
            let mut guard = self.circle.write().expect("circle lock");
            // The other user's approval can take a while. This Circle may have changed meanwhile.
            if consent.circle != Some(membership_tag(guard.as_ref())) {
                return Err(EngineError::CircleChanged);
            }
            if let Some(current) = guard.as_ref() {
                if current.circle_id() != circle_id
                    && current.active_members().len() > 1
                    && !consent.replace_circle
                {
                    return Err(EngineError::LeavesCircle);
                }
                self.reconcile_team_identity(current)?;
            }
            self.storage.save_circle_snapshot(joined.snapshot())?;
            *guard = Some(joined);
        }
        // Credentials armed for the previous circle must not admit devices into the new one.
        *self.pending_pairing.lock().expect("pairing lock") = None;
        self.enforce_live_membership().await;

        let _ = self.events.send(EngineEvent::CircleUpdated {
            circle_id,
            epoch,
            member_count,
        });
        let _ = self.events.send(EngineEvent::PairingCompleted {
            peer: peer_profile.clone(),
            circle_id,
            epoch,
        });

        if let PairCandidate::Direct(address) = via {
            self.remember_pairing_address(circle_id, peer_profile.device_id, *address);
        }
        // Pairing is already durable. A slow first sync must not invalidate the credential.
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), self.ensure_connected(peer_profile.device_id)).await;
        Ok(peer_profile)
    }

    // -------------------------------------------------------------------------
    // Local Clipboard Capture & Outbound Broadcast
    // -------------------------------------------------------------------------

    fn evaluate_capture(&self, probe: &ClipboardProbe, manual: bool) -> CaptureDecision {
        let mut privacy = self.config.read().expect("cfg lock").privacy.clone();
        if manual {
            privacy.capture_enabled = true;
        }
        evaluate_capture_policy(probe, &privacy)
    }

    /// Captures a local multi-representation text/URL/HTML/RTF/Color clipboard event,
    /// enforces privacy & loop policies, persists to SQLCipher + FTS5, and syncs live.
    pub async fn capture_local_text(
        self: &Arc<Self>,
        plain_text: String,
        html: Option<String>,
        rtf: Option<Vec<u8>>,
        probe: &ClipboardProbe,
    ) -> Result<Option<PasteRecord>, EngineError> {
        self.capture_text_inner(plain_text, html, rtf, probe, false, Default::default())
            .await
            .map(|saved| saved.map(|(rec, _)| rec))
            .inspect(|saved| {
                if let Some(record) = saved {
                    self.storage.note_current_clipboard(record.id);
                }
            })
    }

    /// Saves text that stays on this device, classified and routed like any other capture.
    /// Exclusion rules apply; a paused automatic capture does not block this explicit save.
    pub async fn capture_private_text(
        self: &Arc<Self>,
        plain_text: String,
        probe: &ClipboardProbe,
    ) -> Result<Option<PasteRecord>, EngineError> {
        let hints = spaces::TextRoutingHints {
            local_only: true,
            ..Default::default()
        };
        self.capture_text_inner(plain_text, None, None, probe, true, hints)
            .await
            .map(|saved| saved.map(|(rec, _)| rec))
    }

    /// Routes a CLI or browser copy using the classified record and its capture timestamp.
    pub async fn capture_local_text_with_hints(
        self: &Arc<Self>,
        plain_text: String,
        probe: &ClipboardProbe,
        browser_profile: Option<String>,
        tab_domain: Option<String>,
        space: Option<unisync_protocol::SpaceId>,
    ) -> Result<Option<(PasteRecord, crate::spaces::SpaceRoutingDecision)>, EngineError> {
        let hints = spaces::TextRoutingHints {
            local_only: false,
            space,
            browser_profile,
            tab_domain,
            // Native hosts can configure rules directly in storage.
            persisted_rules: Some(self.storage.list_space_routing_rules()?),
        };
        self.capture_text_inner(plain_text, None, None, probe, false, hints)
            .await
    }

    /// Captures a local text/URL/HTML/RTF/Color clipboard event directly into `target_space`
    /// atomically BEFORE persistence, browser relay keying, and live peer fanout so Work-routed
    /// clips are never transiently published or fanned out as Personal.
    ///
    /// When Work-Safe focus lock is active, `SpaceId::Work` still takes Tier 1 precedence.
    pub async fn capture_local_text_in_space(
        self: &Arc<Self>,
        plain_text: String,
        html: Option<String>,
        rtf: Option<Vec<u8>>,
        probe: &ClipboardProbe,
        target_space: unisync_protocol::SpaceId,
    ) -> Result<Option<PasteRecord>, EngineError> {
        let hints = spaces::TextRoutingHints {
            space: Some(target_space),
            ..Default::default()
        };
        self.capture_text_inner(plain_text, html, rtf, probe, false, hints)
            .await
            .map(|saved| saved.map(|(rec, _)| rec))
    }

    /// Explicitly captures a user-initiated text/HTML/RTF paste even when automatic clipboard
    /// capture is paused (`privacy.capture_enabled == false`), while still enforcing self-origin,
    /// concealed/password-manager, and excluded-app policies.
    pub async fn capture_manual_text(
        self: &Arc<Self>,
        plain_text: String,
        html: Option<String>,
        rtf: Option<Vec<u8>>,
        probe: &ClipboardProbe,
    ) -> Result<Option<PasteRecord>, EngineError> {
        self.capture_text_inner(plain_text, html, rtf, probe, true, Default::default())
            .await
            .map(|saved| saved.map(|(rec, _)| rec))
    }

    async fn capture_text_inner(
        self: &Arc<Self>,
        plain_text: String,
        html: Option<String>,
        rtf: Option<Vec<u8>>,
        probe: &ClipboardProbe,
        manual: bool,
        hints: spaces::TextRoutingHints,
    ) -> Result<Option<(PasteRecord, crate::spaces::SpaceRoutingDecision)>, EngineError> {
        let decision = self.evaluate_capture(probe, manual);
        if matches!(decision, CaptureDecision::Ignore { .. }) {
            return Ok(None);
        }
        let decision = if hints.local_only {
            CaptureDecision::CaptureLocalOnly
        } else {
            decision
        };

        let total_raw_bytes = plain_text
            .len()
            .saturating_add(html.as_ref().map_or(0, String::len))
            .saturating_add(rtf.as_ref().map_or(0, Vec::len));
        if total_raw_bytes > unisync_protocol::DEFAULT_MAX_INLINE_BYTES {
            return Err(EngineError::State(
                "clipboard text payload exceeds limit".into(),
            ));
        }

        let (mut primary_type, is_code, code_lang, color_info) = classify_text(&plain_text);

        // Automatic local OTP detection on plain-text clipboard captures
        let (detected_otp_info, detected_expires_at_ms) =
            if html.is_none() && rtf.is_none() && primary_type == PasteType::Text && !is_code {
                let otp_cfg = self.otp_config();
                if otp_cfg.enabled {
                    let probe_input = OtpCaptureInput {
                        raw_text: plain_text.clone(),
                        title: None,
                        sender: None,
                        app_id: probe.source_app_id.clone(),
                        app_name: probe.source_app_name.clone(),
                        channel: OtpChannel::Clipboard,
                        received_at_ms: now_unix_ms(),
                    };
                    (clipboard_otp(&probe_input, &otp_cfg), None)
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

        let text_bytes = plain_text.into_bytes();
        let html_bytes = html.map(String::into_bytes);
        let rtf_bytes = rtf;

        let mut rich_for_hash: Vec<(PasteType, &[u8])> = Vec::new();
        if let Some(ref b) = html_bytes {
            rich_for_hash.push((PasteType::Html, b.as_slice()));
        }
        if let Some(ref b) = rtf_bytes {
            rich_for_hash.push((PasteType::Rtf, b.as_slice()));
        }
        let content_hash = crate::storage::text_content_hash(&text_bytes, rich_for_hash);

        if html_bytes.is_some() && primary_type == PasteType::Text && !is_code {
            primary_type = PasteType::Html;
        }
        if rtf_bytes.is_some() && primary_type == PasteType::Text && !is_code {
            primary_type = PasteType::Rtf;
        }

        let text_rep_type = match primary_type {
            PasteType::Url => PasteType::Url,
            PasteType::Color => PasteType::Color,
            _ => PasteType::Text,
        };

        // Decide which representations must spill to `BlobStore` so the replicated `PasteRecord`
        // stays comfortably below `MAX_BASE_BYTES` (128 KiB) even for multi-MiB text/HTML/RTF.
        let mut spill_html = html_bytes
            .as_ref()
            .is_some_and(|b| b.len() > MAX_INLINE_REPLICATION_BYTES);
        let mut spill_rtf = rtf_bytes
            .as_ref()
            .is_some_and(|b| b.len() > MAX_INLINE_REPLICATION_BYTES);
        let mut spill_text = text_bytes.len() > MAX_INLINE_REPLICATION_BYTES;

        let remaining_inline = |sh: bool, sr: bool, st: bool| -> usize {
            let h = if sh {
                0
            } else {
                html_bytes.as_ref().map_or(0, Vec::len)
            };
            let r = if sr {
                0
            } else {
                rtf_bytes.as_ref().map_or(0, Vec::len)
            };
            let t = if st {
                text_bytes.len().min(MAX_SPILLED_TEXT_PREVIEW_BYTES)
            } else {
                text_bytes.len()
            };
            h.saturating_add(r).saturating_add(t)
        };
        if remaining_inline(spill_html, spill_rtf, spill_text) > MAX_INLINE_REPLICATION_BYTES
            && rtf_bytes.is_some()
        {
            spill_rtf = true;
        }
        if remaining_inline(spill_html, spill_rtf, spill_text) > MAX_INLINE_REPLICATION_BYTES
            && html_bytes.is_some()
        {
            spill_html = true;
        }
        if remaining_inline(spill_html, spill_rtf, spill_text) > MAX_INLINE_REPLICATION_BYTES {
            spill_text = true;
        }

        let _blob_write = self.blob_lifecycle.read().await;
        let blob_store = self.blob_store.clone();
        let (reps, total_size) = tokio::task::spawn_blocking(move || -> Result<_, EngineError> {
            let mut reps = Vec::new();
            let mut total_size = 0u64;

            if let Some(bytes) = html_bytes {
                let len = bytes.len() as u64;
                total_size += len;
                if spill_html {
                    let hash = blob_store.put_bytes(&bytes)?;
                    reps.push(PasteRepresentation {
                        rep_type: PasteType::Html,
                        mime_type: "text/html".into(),
                        size_bytes: len,
                        inline_data: None,
                        blob_ref: Some(BlobRef {
                            blob_hash: hash,
                            total_size_bytes: len,
                            file_name: None,
                            image_width: None,
                            image_height: None,
                            thumbnail_bytes: None,
                            file_manifest: Vec::new(),
                        }),
                    });
                } else {
                    reps.push(PasteRepresentation {
                        rep_type: PasteType::Html,
                        mime_type: "text/html".into(),
                        size_bytes: len,
                        inline_data: Some(bytes),
                        blob_ref: None,
                    });
                }
            }

            if let Some(bytes) = rtf_bytes {
                let len = bytes.len() as u64;
                total_size += len;
                if spill_rtf {
                    let hash = blob_store.put_bytes(&bytes)?;
                    reps.push(PasteRepresentation {
                        rep_type: PasteType::Rtf,
                        mime_type: "text/rtf".into(),
                        size_bytes: len,
                        inline_data: None,
                        blob_ref: Some(BlobRef {
                            blob_hash: hash,
                            total_size_bytes: len,
                            file_name: None,
                            image_width: None,
                            image_height: None,
                            thumbnail_bytes: None,
                            file_manifest: Vec::new(),
                        }),
                    });
                } else {
                    reps.push(PasteRepresentation {
                        rep_type: PasteType::Rtf,
                        mime_type: "text/rtf".into(),
                        size_bytes: len,
                        inline_data: Some(bytes),
                        blob_ref: None,
                    });
                }
            }

            let text_len = text_bytes.len() as u64;
            total_size += text_len;
            if spill_text {
                let hash = blob_store.put_bytes(&text_bytes)?;
                let preview = match std::str::from_utf8(&text_bytes) {
                    Ok(s) => utf8_prefix_bytes(s, MAX_SPILLED_TEXT_PREVIEW_BYTES),
                    Err(_) => text_bytes[..text_bytes.len().min(MAX_SPILLED_TEXT_PREVIEW_BYTES)].to_vec(),
                };
                reps.push(PasteRepresentation {
                    rep_type: text_rep_type,
                    mime_type: "text/plain; charset=utf-8".into(),
                    size_bytes: text_len,
                    inline_data: Some(preview),
                    blob_ref: Some(BlobRef {
                        blob_hash: hash,
                        total_size_bytes: text_len,
                        file_name: None,
                        image_width: None,
                        image_height: None,
                        thumbnail_bytes: None,
                        file_manifest: Vec::new(),
                    }),
                });
            } else {
                reps.push(PasteRepresentation {
                    rep_type: text_rep_type,
                    mime_type: "text/plain; charset=utf-8".into(),
                    size_bytes: text_len,
                    inline_data: Some(text_bytes),
                    blob_ref: None,
                });
            }

            Ok((reps, total_size))
        })
        .await
        .map_err(|e| EngineError::State(e.to_string()))??;

        let hlc = self.clock.tick();
        let rec = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: self.device_id(),
            created_hlc: hlc,
            updated_hlc: hlc,
            copied_hlc: None,
            primary_type,
            content_hash,
            representations: reps,
            source_app_id: probe.source_app_id.clone(),
            source_app_name: probe.source_app_name.clone(),
            is_code_snippet: is_code,
            code_language: code_lang,
            color_info,
            is_pinned: false,
            is_deleted: false,
            tags: Vec::new(),
            ocr_text: None,
            url_title: None,
            total_size_bytes: total_size,
            expires_at_ms: detected_expires_at_ms,
            relay_seen: vec![self.device_id()],
            otp_info: detected_otp_info,
        };

        // A private save must not fold into a code that other devices can see.
        let merge_codes = !hints.local_only;
        let routing = self.resolve_space_with_hints(&rec, hints);
        let saved_opt = self
            .commit_and_broadcast_local_with_index(
                rec,
                &[],
                &crate::storage::PasteSideIndex { team_only: probe.team_only, ..Default::default() },
                decision,
                Some(routing.space),
                merge_codes,
            )
            .await?;
        // Opt-in async URL <title> preview fetch (disabled by default for privacy)
        if let Some(ref saved) = saved_opt {
            if !probe.team_only && saved.primary_type == PasteType::Url
                && saved.url_title.is_none()
                && self.config.read().expect("cfg lock").url_previews_enabled
            {
                if let Some(url) = saved.plain_text_preview() {
                    let eng = self.clone();
                    let id = saved.id;
                    tokio::spawn(async move {
                        if let Some(title) = crate::url_preview::fetch_url_title(&url).await {
                            let _ = eng.set_url_title(id, title).await;
                        }
                    });
                }
            }
        }
        Ok(saved_opt.map(|saved| (saved, routing)))
    }

    /// Loads the full bytes of a `PasteRepresentation` (resolving spilled `BlobRef`s from local
    /// `BlobStore` or connected circle peers before falling back to `inline_data`).
    pub async fn load_representation_bytes(
        self: &Arc<Self>,
        item_id: Uuid,
        rep: &PasteRepresentation,
        preferred_peer: Option<DeviceId>,
    ) -> Result<Vec<u8>, EngineError> {
        if let Some(bref) = &rep.blob_ref {
            return self
                .pull_remote_blob(item_id, bref.blob_hash, bref.total_size_bytes, preferred_peer)
                .await;
        }
        if let Some(inline) = &rep.inline_data {
            return Ok(inline.clone());
        }
        Err(EngineError::State(
            "representation contains neither blob_ref nor inline_data".into(),
        ))
    }

    /// Captures a local image, seals it in `BlobStore`, persists metadata, and syncs live.
    pub async fn capture_local_image(
        self: &Arc<Self>,
        raw_bytes: Vec<u8>,
        mime_type: String,
        width: Option<u32>,
        height: Option<u32>,
        thumbnail_bytes: Option<Vec<u8>>,
        probe: &ClipboardProbe,
    ) -> Result<Option<PasteRecord>, EngineError> {
        self.capture_image_inner(
            raw_bytes,
            mime_type,
            width,
            height,
            thumbnail_bytes,
            probe,
            self.evaluate_capture(probe, false),
            Some(self.storage.clipboard_image_capture()),
            None,
            || Ok(None),
        )
        .await
    }

    /// Explicitly captures a user-initiated image paste even when automatic capture is paused,
    /// while still enforcing privacy/exclusion policies.
    pub async fn capture_manual_image(
        self: &Arc<Self>,
        raw_bytes: Vec<u8>,
        mime_type: String,
        width: Option<u32>,
        height: Option<u32>,
        thumbnail_bytes: Option<Vec<u8>>,
        probe: &ClipboardProbe,
    ) -> Result<Option<PasteRecord>, EngineError> {
        self.capture_image_inner(
            raw_bytes,
            mime_type,
            width,
            height,
            thumbnail_bytes,
            probe,
            self.evaluate_capture(probe, true),
            None,
            None,
            || Ok(None),
        )
        .await
    }

    /// Screenshots originate in the photo library, independently of the OS clipboard.
    pub async fn capture_screenshot(
        self: &Arc<Self>,
        bytes: Vec<u8>,
        mime_type: String,
        share: bool,
    ) -> Result<Option<PasteRecord>, EngineError> {
        self.capture_screenshot_with_preview(bytes, mime_type, share, None, || Ok(None)).await
    }

    /// A sampled preview keeps long images viewable within Android's per-call bitmap limits.
    /// If a newer action superseded this capture, retain its original position
    /// and replicate it as history without writing any peer's live clipboard.
    /// The callback checks clipboard ordering and opt-in after the slow blob write.
    pub async fn capture_screenshot_with_preview(
        self: &Arc<Self>,
        bytes: Vec<u8>,
        mime_type: String,
        share: bool,
        preview: Option<Vec<u8>>,
        history_at_ms: impl FnOnce() -> Result<Option<u64>, EngineError>,
    ) -> Result<Option<PasteRecord>, EngineError> {
        self.capture_screenshot_revision(bytes, mime_type, share, preview, None, history_at_ms)
            .await
    }

    /// A scrolling capture can rewrite one MediaStore insertion repeatedly.
    /// Only the watcher for that insertion knows its previous successful import.
    pub async fn capture_screenshot_revision(
        self: &Arc<Self>,
        bytes: Vec<u8>,
        mime_type: String,
        share: bool,
        preview: Option<Vec<u8>>,
        previous: Option<Uuid>,
        history_at_ms: impl FnOnce() -> Result<Option<u64>, EngineError>,
    ) -> Result<Option<PasteRecord>, EngineError> {
        let probe = ClipboardProbe {
            platform: Some(PlatformKind::Android),
            source_app_name: Some("Screenshot".into()),
            ..Default::default()
        };
        let mut decision = self.evaluate_capture(&probe, false);
        if !share && !matches!(decision, CaptureDecision::Ignore { .. }) {
            decision = CaptureDecision::CaptureLocalOnly;
        }
        self.capture_image_inner(bytes, mime_type, None, None, preview, &probe, decision, None, previous, history_at_ms).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn capture_image_inner(
        self: &Arc<Self>,
        raw_bytes: Vec<u8>,
        mime_type: String,
        width: Option<u32>,
        height: Option<u32>,
        thumbnail_bytes: Option<Vec<u8>>,
        probe: &ClipboardProbe,
        decision: CaptureDecision,
        clipboard_image_capture: Option<crate::storage::ClipboardImageCapture>,
        previous_screenshot: Option<Uuid>,
        history_at_ms: impl FnOnce() -> Result<Option<u64>, EngineError>,
    ) -> Result<Option<PasteRecord>, EngineError> {
        if matches!(decision, CaptureDecision::Ignore { .. }) {
            return Ok(None);
        }

        let size = raw_bytes.len() as u64;
        let _blob_write = self.blob_lifecycle.read().await;
        let blob_store = self.blob_store.clone();
        let blob_hash = tokio::task::spawn_blocking(move || blob_store.put_bytes(&raw_bytes))
            .await
            .map_err(|e| EngineError::State(e.to_string()))??;
        let thumbnail_bytes = thumbnail_bytes.filter(|b| b.len() <= MAX_INLINE_THUMBNAIL_BYTES);
        let hlc = self.clock.tick();
        let history_at_ms = history_at_ms()?;
        let extra = crate::storage::PasteSideIndex {
            clipboard_image_capture,
            previous_screenshot,
            history_only: history_at_ms.is_some(),
            team_only: probe.team_only,
            ..Default::default()
        };
        let captured = history_at_ms.map_or(hlc, |ms| {
            unisync_protocol::HlcTimestamp::new(ms.min(hlc.physical_ms), 0, self.device_id())
        });
        let ext = clipboard_download::image_extension(&mime_type);

        let rec = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: self.device_id(),
            created_hlc: captured,
            updated_hlc: hlc,
            copied_hlc: None,
            primary_type: PasteType::Image,
            content_hash: blob_hash,
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Image,
                mime_type,
                inline_data: None,
                blob_ref: Some(BlobRef {
                    blob_hash,
                    total_size_bytes: size,
                    file_name: Some(format!("image-{}.{ext}", captured.physical_ms)),
                    image_width: width,
                    image_height: height,
                    thumbnail_bytes,
                    file_manifest: Vec::new(),
                }),
                size_bytes: size,
            }],
            source_app_id: probe.source_app_id.clone(),
            source_app_name: probe.source_app_name.clone(),
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: Vec::new(),
            ocr_text: None,
            url_title: None,
            total_size_bytes: size,
            expires_at_ms: None,
            relay_seen: vec![self.device_id()],
            otp_info: None,
        };

        self.commit_and_broadcast_local_with_index(rec, &[], &extra, decision, None, true)
            .await
    }

    /// Registers a directory used to stage materialized remote clipboard files so paths inside
    /// it are never recaptured as new local clipboard items.
    pub fn register_staging_root(&self, root: &Path) {
        self.materialized_clipboard
            .lock()
            .expect("materialized clipboard lock")
            .register_staging_root(root);
    }

    /// Records a specific file or directory path materialized from a remote clipboard item so
    /// re-reading that staged path never recaptures it as a new local paste.
    pub fn note_staged_remote_path(&self, path: &Path) {
        self.materialized_clipboard
            .lock()
            .expect("materialized clipboard lock")
            .note_staged_path(path);
    }

    /// Records that `record` was materialized onto the local OS clipboard (from a remote arrival
    /// or explicit history paste) so immediate recaptures lacking an origin marker are suppressed.
    pub fn note_clipboard_materialized(&self, record: &PasteRecord, plain_text_only: bool) {
        self.storage.note_current_clipboard(record.id);
        self.materialized_clipboard
            .lock()
            .expect("materialized clipboard lock")
            .note_materialized(record, plain_text_only);
    }

    /// Returns true when `path` points to a staged remote clipboard file/directory materialized
    /// by UniSync (either under a registered staging root or persisted in `component_sources`).
    pub fn is_materialized_staged_path(&self, path: &Path) -> bool {
        let normalized = crate::storage::normalize_path_key(path);
        if self
            .materialized_clipboard
            .lock()
            .expect("materialized clipboard lock")
            .is_staged_path(&normalized)
        {
            return true;
        }
        self.storage
            .is_remote_component_source(self.device_id(), path)
            .unwrap_or(false)
    }

    /// Captures local files (referencing files > 32 MiB in place without duplicating bytes on disk!),
    /// broadcasting only the lightweight metadata + BLAKE3 manifest so remote peers pull bytes lazily on paste.
    pub async fn capture_local_files(
        self: &Arc<Self>,
        paths: Vec<PathBuf>,
        probe: &ClipboardProbe,
    ) -> Result<Option<PasteRecord>, EngineError> {
        self.add_files_to_history(paths, probe).await.inspect(|saved| {
            if let Some(record) = saved {
                self.storage.note_current_clipboard(record.id);
            }
        })
    }

    /// An import can sync to other devices without replacing this device's OS clipboard.
    pub async fn add_files_to_history(
        self: &Arc<Self>,
        paths: Vec<PathBuf>,
        probe: &ClipboardProbe,
    ) -> Result<Option<PasteRecord>, EngineError> {
        self.capture_files_inner(paths, probe, false).await
    }

    /// Explicitly captures user-selected local files even when automatic capture is paused,
    /// while still enforcing privacy/exclusion policies.
    pub async fn capture_manual_files(
        self: &Arc<Self>,
        paths: Vec<PathBuf>,
        probe: &ClipboardProbe,
    ) -> Result<Option<PasteRecord>, EngineError> {
        self.capture_files_inner(paths, probe, true).await
    }

    /// A Team file selection is local until the user sends it. Staging must
    /// never enqueue a personal clipboard replica or a browser relay.
    pub async fn stage_team_file(
        self: &Arc<Self>,
        path: PathBuf,
    ) -> Result<Option<PasteRecord>, EngineError> {
        let probe = ClipboardProbe { team_only: true, ..Default::default() };
        self.capture_files_inner(vec![path], &probe, true).await
    }

    async fn capture_files_inner(
        self: &Arc<Self>,
        paths: Vec<PathBuf>,
        probe: &ClipboardProbe,
        manual: bool,
    ) -> Result<Option<PasteRecord>, EngineError> {
        let decision = self.evaluate_capture(probe, manual);
        if matches!(decision, CaptureDecision::Ignore { .. }) || paths.is_empty() {
            return Ok(None);
        }

        let mut unique_paths = Vec::with_capacity(paths.len());
        let mut seen_paths = HashSet::new();
        for path in paths {
            if !path.exists() {
                continue;
            }
            let key = crate::storage::normalize_path_key(&path);
            if seen_paths.insert(key) {
                unique_paths.push(path);
            }
        }
        if unique_paths.is_empty() {
            return Ok(None);
        }
        if unique_paths
            .iter()
            .all(|path| self.is_materialized_staged_path(path))
        {
            debug!("ignored recapture of materialized staged remote file path(s)");
            return Ok(None);
        }

        let _blob_write = self.blob_lifecycle.read().await;
        let blob_store = self.blob_store.clone();
        struct IngestedBundle {
            manifest: Vec<FileEntry>,
            local_refs: Vec<(usize, PathBuf)>,
            spilled_components: Vec<([u8; 32], PathBuf)>,
            spilled_manifest: Option<([u8; 32], u64)>,
            child_hashes: Vec<[u8; 32]>,
            total_size: u64,
            stored_media_bytes: u64,
            bundle_hash: [u8; 32],
            file_name: Option<String>,
        }

        let ingested = tokio::task::spawn_blocking(move || -> Result<Option<IngestedBundle>, EngineError> {
            let mut manifest = Vec::new();
            let mut local_refs = Vec::new();
            let mut spilled_components = Vec::new();
            let mut total_size = 0u64;
            let mut stored_media_bytes = 0u64;
            let mut primary_hash = [0u8; 32];
            let mut single_name = None;

            let mut used_roots = HashSet::new();
            let mut flat_files: Vec<(String, PathBuf, bool)> = Vec::new();
            for (idx, path) in unique_paths.iter().enumerate() {
                let raw_root = path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .filter(|s| !s.is_empty() && s != "." && s != "..")
                    .unwrap_or_else(|| format!("item-{idx}"));
                if validate_relative_path(&raw_root).is_err() {
                    continue;
                }
                if path.is_file() {
                    let root_name = disambiguate_root_name(&raw_root, false, &mut used_roots);
                    flat_files.push((root_name, path.clone(), false));
                } else if path.is_dir() {
                    let root_name = disambiguate_root_name(&raw_root, true, &mut used_roots);
                    collect_clipboard_dir_entries(path, &root_name, &mut flat_files);
                }
            }

            let mut names = std::collections::HashSet::new();
            for (idx, (rel_path, path, is_dir)) in flat_files.iter().enumerate() {
                if validate_relative_path(rel_path).is_err() {
                    continue;
                }
                if !names.insert(rel_path) {
                    return Err(EngineError::State(format!(
                        "duplicate clipboard path {rel_path}"
                    )));
                }
                if *is_dir {
                    if idx == 0 {
                        single_name = Some(rel_path.clone());
                    }
                    manifest.push(FileEntry {
                        relative_path: rel_path.clone(),
                        size_bytes: 0,
                        blake3: [0u8; 32],
                        is_dir: true,
                        unix_mode: None,
                    });
                    continue;
                }
                let (hash, size, ref_path) = blob_store.ingest_local_file(path)?;
                if single_name.is_none() || (idx == 0) {
                    primary_hash = hash;
                    single_name = Some(rel_path.clone());
                }
                if let Some(rp) = ref_path {
                    local_refs.push((manifest.len(), rp.clone()));
                    spilled_components.push((hash, rp));
                } else {
                    stored_media_bytes = stored_media_bytes.saturating_add(size);
                }
                total_size = total_size.saturating_add(size);
                manifest.push(FileEntry {
                    relative_path: rel_path.clone(),
                    size_bytes: size,
                    blake3: hash,
                    is_dir: false,
                    unix_mode: None,
                });
            }

            if manifest.is_empty() {
                return Ok(None);
            }

            let bundle_hash = if manifest.len() == 1 {
                primary_hash
            } else {
                let mut h = blake3::Hasher::new();
                for e in &manifest {
                    h.update(e.relative_path.as_bytes());
                    h.update(&e.blake3);
                }
                *h.finalize().as_bytes()
            };

            let file_name = if manifest.len() == 1 {
                single_name
            } else {
                Some(format!("{} files", manifest.len()))
            };

            let mut manifest_cbor = Vec::new();
            ciborium::into_writer(&manifest, &mut manifest_cbor)
                .map_err(|e| EngineError::State(format!("manifest encode failed: {e}")))?;
            let mut spilled_manifest = None;
            let mut child_hashes = Vec::new();
            if manifest_cbor.len() > MAX_INLINE_MANIFEST_CBOR_BYTES {
                let manifest_hash = blob_store.put_bytes(&manifest_cbor)?;
                child_hashes = manifest
                    .iter()
                    .filter(|e| !e.is_dir)
                    .map(|e| e.blake3)
                    .collect();
                spilled_manifest = Some((manifest_hash, manifest_cbor.len() as u64));
                stored_media_bytes = stored_media_bytes.saturating_add(manifest_cbor.len() as u64);
                manifest.clear();
                local_refs.clear();
            }

            Ok(Some(IngestedBundle {
                manifest,
                local_refs,
                spilled_components,
                spilled_manifest,
                child_hashes,
                total_size,
                stored_media_bytes,
                bundle_hash,
                file_name,
            }))
        })
        .await
        .map_err(|e| EngineError::State(e.to_string()))??;

        let Some(bundle) = ingested else {
            return Ok(None);
        };

        let mut reps = vec![PasteRepresentation {
            rep_type: PasteType::File,
            mime_type: "application/octet-stream".into(),
            inline_data: None,
            blob_ref: Some(BlobRef {
                blob_hash: bundle.bundle_hash,
                total_size_bytes: bundle.total_size,
                file_name: bundle.file_name,
                image_width: None,
                image_height: None,
                thumbnail_bytes: None,
                file_manifest: bundle.manifest,
            }),
            size_bytes: bundle.total_size,
        }];
        if let Some((manifest_hash, manifest_size)) = bundle.spilled_manifest {
            reps.push(PasteRepresentation {
                rep_type: PasteType::File,
                mime_type: SPILLED_MANIFEST_MIME.into(),
                inline_data: None,
                blob_ref: Some(BlobRef {
                    blob_hash: manifest_hash,
                    total_size_bytes: manifest_size,
                    file_name: Some("manifest.cbor".into()),
                    image_width: None,
                    image_height: None,
                    thumbnail_bytes: None,
                    file_manifest: Vec::new(),
                }),
                size_bytes: manifest_size,
            });
        }

        let hlc = self.clock.tick();
        let rec = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: self.device_id(),
            created_hlc: hlc,
            updated_hlc: hlc,
            copied_hlc: None,
            primary_type: PasteType::File,
            content_hash: bundle.bundle_hash,
            representations: reps,
            source_app_id: probe.source_app_id.clone(),
            source_app_name: probe.source_app_name.clone(),
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: Vec::new(),
            ocr_text: None,
            url_title: None,
            total_size_bytes: bundle.total_size,
            expires_at_ms: None,
            relay_seen: vec![self.device_id()],
            otp_info: None,
        };

        unisync_protocol::encode_frame(&WireMessage::PushPaste(rec.clone()))
            .map_err(NetworkError::from)?;
        let spilled_components = if bundle.spilled_manifest.is_some() {
            bundle.spilled_components.as_slice()
        } else {
            &[]
        };
        let extra = crate::storage::PasteSideIndex {
            manifest_hashes: &bundle.child_hashes,
            component_sources: spilled_components,
            stored_media_bytes: Some(bundle.stored_media_bytes),
            team_only: probe.team_only,
            ..Default::default()
        };
        self.commit_and_broadcast_local_with_index(
            rec,
            &bundle.local_refs,
            &extra,
            decision,
            None,
            true,
        )
        .await
    }

    async fn commit_and_broadcast_local_with_index(
        self: &Arc<Self>,
        rec: PasteRecord,
        local_refs: &[(usize, PathBuf)],
        extra: &crate::storage::PasteSideIndex<'_>,
        decision: CaptureDecision,
        explicit_space: Option<unisync_protocol::SpaceId>,
        merge_codes: bool,
    ) -> Result<Option<PasteRecord>, EngineError> {
        if extra.team_only {
            // Every explicit share needs its own review ID, even if the user just shared identical bytes.
            let space = explicit_space.unwrap_or_else(|| self.resolve_space_for_capture(&rec).space);
            let inserted = self.storage.insert_paste_inner(
                &rec, local_refs, extra, false, SharingScope::Local, &[], None, 0, Some((space, false)),
            )?;
            return Ok(match inserted {
                InsertOutcome::Inserted(saved) => Some(saved),
                _ => None,
            });
        }
        if self
            .materialized_clipboard
            .lock()
            .expect("materialized clipboard lock")
            .matches_recent_materialization(self.device_id(), &rec, &decision)
        {
            debug!(
                primary_type = ?rec.primary_type,
                "suppressed recapture of recently materialized clipboard item"
            );
            return Ok(None);
        }

        let scope = match decision {
            CaptureDecision::CaptureAll => SharingScope::Circle,
            CaptureDecision::CaptureSkippingApplePeers => SharingScope::NonApple,
            CaptureDecision::CaptureLocalOnly | CaptureDecision::Ignore { .. } => SharingScope::Local,
        };
        let resolved_space = match explicit_space {
            Some(space) => {
                let st = self.spaces_runtime.state.read().expect("spaces lock");
                if st.enabled && st.work_safe {
                    unisync_protocol::SpaceId::Work
                } else {
                    space
                }
            }
            None => self.resolve_space_for_capture(&rec).space,
        };
        let peers = if extra.history_only {
            Vec::new()
        } else {
            self.live_replica_recipients_for_space(scope, resolved_space, None).await
        };
        let browser_relay_key = (!extra.history_only && resolved_space == unisync_protocol::SpaceId::Personal)
            .then(|| self.browser_relay_key(scope, &rec))
            .flatten();
        // A window of zero switches the one-time-code merge off.
        let dedup_window_secs = if merge_codes {
            self.otp_config().dedup_window_secs
        } else {
            0
        };
        let outcome = self.transfers.with_retained_frame(extra.previous_screenshot, |retained| {
            // A retained source must also be excluded from the storage budget trim.
            let _retained = retained
                .map(|id| self.storage.protect_clipboard_read(ClipboardReadTarget::Sharing(id)));
            self.storage.insert_paste_inner(
                &rec,
                local_refs,
                extra,
                true,
                scope,
                &peers,
                browser_relay_key.as_deref(),
                dedup_window_secs,
                Some((resolved_space, false)),
            )
        })?;
        let saved = match outcome {
            InsertOutcome::Inserted(r) | InsertOutcome::PromotedExisting(r) => r,
            InsertOutcome::ReplacedScreenshot(r, deletion) => {
                self.remove_clipboard_bridge(deletion.item_id());
                let _ = self.events.send(EngineEvent::ItemMutated(deletion));
                if scope != SharingScope::Local {
                    self.request_delete_repair();
                }
                r
            }
            InsertOutcome::SuppressedDuplicateImage
            | InsertOutcome::SuppressedDuplicateFile
            | InsertOutcome::SuppressedRemoteEcho
            | InsertOutcome::IgnoredOlderThanExisting => {
                return Ok(None);
            }
        };

        if !extra.history_only {
            self.materialized_clipboard
                .lock()
                .expect("materialized clipboard lock")
                .clear_materialized();
        }
        let _ = self.events.send(EngineEvent::LocalPasteCaptured(saved.clone()));
        if extra.history_only {
            if scope != SharingScope::Local {
                self.replica_wake.notify_one();
                self.mailbox_wake.notify_one();
            }
        } else {
            self.queue_live_replica(peers);
        }

        Ok(Some(saved))
    }

    /// Promotes an existing visible clipboard item to the top of history after an
    /// in-app re-copy, preserving its identity, pin, tags, edits, and attachments,
    /// while broadcasting the recency bump to paired Circle devices without creating
    /// duplicate rows or echo loops.
    pub async fn promote_item(
        self: &Arc<Self>,
        item_id: Uuid,
    ) -> Result<Option<PasteRecord>, EngineError> {
        let Some(existing) = self.storage.get_item(item_id)? else {
            return Ok(None);
        };
        if existing.is_deleted {
            return Ok(None);
        }
        if let Some(latest_visible) = self.storage.max_visible_updated_hlc()? {
            self.clock.observe(latest_visible);
        }
        let promoted_hlc = self.item_mutation_timestamp(item_id)?;
        let scope = self.storage.item_replication_scope(item_id)?;
        let (peers, browser_relay_key) = match (scope, self.storage.outbound_space(item_id)?) {
            (Some(scope), Some(space)) if scope != SharingScope::Local => {
                let grant = self.active_bridge_grant(item_id, now_unix_ms());
                let peers = self.live_replica_recipients_for_space(scope, space, grant.as_ref()).await;
                let browser = (space == unisync_protocol::SpaceId::Personal)
                    .then(|| self.browser_relay_key(scope, &existing))
                    .flatten();
                (peers, browser)
            }
            _ => (Vec::new(), None),
        };
        let capture_id = Uuid::now_v7();
        let Some(promoted) = self.storage.promote_item_with_offers(
            item_id,
            promoted_hlc,
            capture_id,
            &peers,
            browser_relay_key.as_deref(),
        )? else {
            return Ok(None);
        };

        // Keep self-write echo suppression active for the promoted clip so the OS
        // clipboard write that triggered this promotion is never recaptured as a duplicate.
        self.note_clipboard_materialized(&promoted, false);

        let _ = self
            .events
            .send(EngineEvent::LocalPasteCaptured(promoted.clone()));
        self.replica_wake.notify_one();

        self.queue_live_replica(peers);

        Ok(Some(promoted))
    }

    // -------------------------------------------------------------------------
    // Cross-Device Mutations (Delete, Pin, Tag, Edit, OCR)
    // -------------------------------------------------------------------------

    fn item_mutation_timestamp(&self, item_id: Uuid) -> Result<unisync_protocol::HlcTimestamp, EngineError> {
        let tick = self.clock.tick();
        let Some(stored) = self.storage.get_item(item_id)?.map(|item| item.updated_hlc) else {
            return Ok(tick);
        };
        if tick > stored {
            return Ok(tick);
        }
        let (physical, logical) = match stored.logical.checked_add(1) {
            Some(logical) => (stored.physical_ms, logical),
            None => (stored.physical_ms.saturating_add(1), 0),
        };
        Ok(unisync_protocol::HlcTimestamp::new(physical, logical, self.device_id()))
    }

    /// Commit only the reviewed local selection. Keep routing fixed through the
    /// transaction, then notify local views without queuing remote deletions.
    pub fn clear_unpinned_local(&self, token: &str) -> Result<usize, EngineError> {
        let hlc = self.clock.tick();
        let ids = {
            let state = self.spaces_runtime.state.read().expect("spaces lock");
            self.storage.clear_unpinned_local(&state, token, hlc)?
        };
        for &item_id in &ids {
            self.remove_clipboard_bridge(item_id);
            let _ = self.events.send(EngineEvent::ItemMutated(PasteMutation::Delete { item_id, hlc }));
        }
        if !ids.is_empty() {
            self.replica_wake.notify_one();
        }
        Ok(ids.len())
    }

    pub async fn delete_item(
        self: &Arc<Self>,
        item_id: Uuid,
        local_only: bool,
    ) -> Result<bool, EngineError> {
        let mutation = PasteMutation::Delete {
            item_id,
            hlc: self.item_mutation_timestamp(item_id)?,
        };
        let changed = self.storage.apply_mutation(&mutation, local_only)?;
        if changed {
            self.record_deletion(mutation, local_only);
        }
        Ok(changed)
    }

    fn record_deletion(&self, mutation: PasteMutation, local_only: bool) {
        self.remove_clipboard_bridge(mutation.item_id());
        let _ = self.events.send(EngineEvent::ItemMutated(mutation));
        if local_only {
            self.replica_wake.notify_one();
        } else {
            self.request_delete_repair();
        }
    }

    pub fn delete_for_undo(
        &self,
        item_id: Uuid,
        local_only: bool,
        unconfirmed: bool,
        expected_scope: SpaceScope,
    ) -> Result<Option<DeletionRevision>, EngineError> {
        let hlc = self.item_mutation_timestamp(item_id)?;
        let mutation = PasteMutation::Delete { item_id, hlc };
        let deleted_at_ms = now_unix_ms() as i64;
        let state = self.spaces_runtime.state.read().expect("spaces lock");
        let space = state.effective_space();
        // The source Space can change between the user's tap and the background write.
        if space != expected_scope.to_space_id() {
            return Ok(None);
        }
        let changed = self.storage.delete_for_undo(&mutation, local_only, unconfirmed, space, deleted_at_ms)?;
        drop(state);
        if !changed {
            return Ok(None);
        }
        self.record_deletion(mutation, local_only);
        let change = if local_only {
            DeletionChange::Local { deleted_at_ms }
        } else {
            DeletionChange::Synced { revision: hlc }
        };
        Ok(Some(DeletionRevision { item_id, space, change }))
    }

    /// Undo must never turn a local removal into a synced restore, or reverse a newer delete.
    pub fn undo_deletion(&self, item_id: Uuid, deleted: DeletionRevision) -> Result<bool, EngineError> {
        let mutation = PasteMutation::Restore {
            item_id,
            hlc: self.item_mutation_timestamp(item_id)?,
        };
        let state = self.spaces_runtime.state.read().expect("spaces lock");
        let space = state.effective_space();
        if deleted.item_id != item_id {
            return Ok(false);
        }
        if deleted.space != space {
            return Err(EngineError::State("Return to the original Space to undo".into()));
        }
        let changed = match deleted.change {
            DeletionChange::Local { deleted_at_ms } => {
                self.storage.restore_local_deletion(item_id, Some(deleted_at_ms), space)?
            }
            DeletionChange::Synced { revision } => {
                if revision.node_id != self.device_id() || revision.physical_ms > i64::MAX as u64 {
                    return Ok(false);
                }
                self.storage.undo_synced_deletion(&mutation, revision, space)?
            }
        };
        drop(state);
        if changed {
            let _ = self.events.send(EngineEvent::ItemMutated(mutation));
            self.replica_wake.notify_one();
        }
        Ok(changed)
    }

    pub async fn set_pinned(self: &Arc<Self>, item_id: Uuid, pinned: bool) -> Result<bool, EngineError> {
        let mutation = PasteMutation::SetPinned {
            item_id,
            pinned,
            hlc: self.item_mutation_timestamp(item_id)?,
        };
        let changed = self.storage.apply_mutation(&mutation, false)?;
        if changed {
            let _ = self.events.send(EngineEvent::ItemMutated(mutation));
            self.replica_wake.notify_one();
        }
        Ok(changed)
    }

    pub async fn set_tags(
        self: &Arc<Self>,
        item_id: Uuid,
        tags: Vec<String>,
    ) -> Result<bool, EngineError> {
        let mutation = PasteMutation::SetTags {
            item_id,
            tags,
            hlc: self.item_mutation_timestamp(item_id)?,
        };
        let changed = self.storage.apply_mutation(&mutation, false)?;
        if changed {
            let _ = self.events.send(EngineEvent::ItemMutated(mutation));
            self.replica_wake.notify_one();
        }
        Ok(changed)
    }

    pub async fn edit_text(
        self: &Arc<Self>,
        item_id: Uuid,
        new_text: String,
        new_html: Option<String>,
    ) -> Result<bool, EngineError> {
        let mutation = PasteMutation::EditText {
            item_id,
            new_text,
            new_html,
            hlc: self.item_mutation_timestamp(item_id)?,
        };
        let changed = self.storage.apply_mutation(&mutation, false)?;
        if changed {
            let _ = self.events.send(EngineEvent::ItemMutated(mutation));
            self.replica_wake.notify_one();
        }
        Ok(changed)
    }

    pub async fn set_ocr_text(
        self: &Arc<Self>,
        item_id: Uuid,
        mut ocr_text: String,
    ) -> Result<bool, EngineError> {
        let mut end = ocr_text.len().min(15 * 1024);
        while !ocr_text.is_char_boundary(end) {
            end -= 1;
        }
        ocr_text.truncate(end);
        let mutation = PasteMutation::SetOcrText {
            item_id,
            ocr_text,
            hlc: self.item_mutation_timestamp(item_id)?,
        };
        let changed = self.storage.apply_mutation(&mutation, false)?;
        if changed {
            let _ = self.events.send(EngineEvent::ItemMutated(mutation));
            self.replica_wake.notify_one();
        }
        Ok(changed)
    }

    pub async fn set_url_title(
        self: &Arc<Self>,
        item_id: Uuid,
        url_title: String,
    ) -> Result<bool, EngineError> {
        let mutation = PasteMutation::SetUrlTitle {
            item_id,
            url_title,
            hlc: self.item_mutation_timestamp(item_id)?,
        };
        let changed = self.storage.apply_mutation(&mutation, false)?;
        if changed {
            let _ = self.events.send(EngineEvent::ItemMutated(mutation));
            self.replica_wake.notify_one();
        }
        Ok(changed)
    }

    /// Restores a deleted item (supports 60-second Undo window for local-only, synced,
    /// and dual-deleted items).
    pub async fn restore_item(self: &Arc<Self>, item_id: Uuid) -> Result<bool, EngineError> {
        let local_restored = self.storage.restore_local_only_deleted(item_id)?;
        let needs_synced_restore = self
            .storage
            .get_item(item_id)?
            .is_some_and(|rec| rec.is_deleted);
        let synced_restored = if needs_synced_restore {
            let mutation = PasteMutation::Restore {
                item_id,
                hlc: self.item_mutation_timestamp(item_id)?,
            };
            let changed = self.storage.apply_mutation(&mutation, false)?;
            if changed {
                let _ = self.events.send(EngineEvent::ItemMutated(mutation));
            }
            changed
        } else {
            false
        };
        if local_restored && !synced_restored {
            let mutation = PasteMutation::Restore {
                item_id,
                hlc: self.item_mutation_timestamp(item_id)?,
            };
            let _ = self.events.send(EngineEvent::ItemMutated(mutation));
        }
        if local_restored || synced_restored {
            self.replica_wake.notify_one();
            return Ok(true);
        }
        Ok(false)
    }

    // -------------------------------------------------------------------------
    // Ephemeral Cross-Device OTP Bridge, Smart Views & Local IMAP Watcher
    // -------------------------------------------------------------------------

    /// Returns the active OTP engine configuration (loaded from `<data_dir>/otp_config.json`).
    pub fn otp_config(&self) -> OtpConfig {
        self.otp_config.read().expect("otp cfg lock").clone()
    }

    /// Validate new and changed rules, preserving unchanged unsupported rules
    /// from older profiles so users can disable OTP or remove rules individually.
    pub fn set_otp_config(&self, config: OtpConfig) -> Result<OtpConfig, EngineError> {
        // Sanitization truncates the list but leaves raw patterns (including padding) intact.
        let config = config.sanitized();
        let data_dir = self.config.read().expect("cfg lock").data_dir.clone();
        let mut active = self.otp_config.write().expect("otp cfg lock");
        let mut unchanged: Vec<_> = active.custom_rules.iter().collect();
        for (idx, rule) in config.custom_rules.iter().enumerate() {
            // Consume each exact match once. Duplicates cannot inherit an
            // exception, and a removed rule must validate if added again.
            if let Some(pos) = unchanged.iter().position(|old| *old == rule) {
                unchanged.swap_remove(pos);
                continue;
            }
            if let Err(err) = validate_otp_regex(&rule.pattern) {
                let label = if !rule.name.trim().is_empty() {
                    rule.name.trim().to_string()
                } else if !rule.id.trim().is_empty() {
                    rule.id.trim().to_string()
                } else {
                    format!("#{}", idx + 1)
                };
                return Err(EngineError::State(format!(
                    "invalid custom OTP rule '{label}': {err}"
                )));
            }
        }
        save_otp_config_file(&data_dir, &config)?;
        *active = config.clone();
        drop(active);
        if !config.enabled {
            self.stop_imap_watcher();
        }
        Ok(config)
    }

    /// Runs local context-aware OTP extraction, persists a minimal privacy-preserving `PasteRecord`
    /// (Text representation contains ONLY the verification code — never the raw message body),
    /// performs cross-source deduplication within `dedup_window_secs`, and broadcasts across the Circle.
    pub async fn capture_otp(
        self: &Arc<Self>,
        input: OtpCaptureInput,
    ) -> Result<Option<PasteRecord>, EngineError> {
        let cfg = self.otp_config();
        // Passive sources have no foreground Work context. Only an explicit
        // clipboard capture follows the selected Space and its routing rules.
        let personal_source = input.channel != OtpChannel::Clipboard;
        if personal_source && (self.get_spaces_state().work_safe
            || self.local_allowed_spaces() & unisync_protocol::SPACE_MASK_PERSONAL == 0)
        {
            return Ok(None);
        }
        let Some(extracted) = extract_otp(&input, &cfg) else {
            return Ok(None);
        };
        if input.channel == OtpChannel::Imap && extracted.expires_at_ms <= now_unix_ms() {
            return Ok(None);
        }

        let expires_at_ms = Some(extracted.expires_at_ms);
        let code_bytes = extracted.code.as_bytes().to_vec();
        let size = code_bytes.len() as u64;
        let content_hash = *blake3::hash(extracted.normalized_code.as_bytes()).as_bytes();
        let hlc = self.clock.tick();
        let source_app_name = input
            .app_name
            .clone()
            .or_else(|| extracted.otp_info.service_name.clone());

        let rec = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: self.device_id(),
            created_hlc: hlc,
            updated_hlc: hlc,
            copied_hlc: None,
            primary_type: PasteType::Text,
            content_hash,
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Text,
                mime_type: "text/plain; charset=utf-8".into(),
                inline_data: Some(code_bytes),
                blob_ref: None,
                size_bytes: size,
            }],
            source_app_id: input.app_id,
            source_app_name,
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: Vec::new(),
            ocr_text: None,
            url_title: None,
            total_size_bytes: size,
            expires_at_ms,
            relay_seen: vec![self.device_id()],
            otp_info: Some(extracted.otp_info),
        };

        let scope = SharingScope::Circle;
        // Background code captures must never follow the foreground Work filter.
        let resolved_space = if personal_source {
            unisync_protocol::SpaceId::Personal
        } else {
            self.resolve_space_for_capture(&rec).space
        };
        let peers = self
            .live_replica_recipients_for_space(scope, resolved_space, None)
            .await;
        let browser_relay_key = (resolved_space == unisync_protocol::SpaceId::Personal)
            .then(|| self.browser_relay_key(scope, &rec))
            .flatten();
        let outcome = {
            // The route lookup awaits peers. Recheck opt-in and hold the privacy
            // settings through the synchronous insert, never through an await.
            let _privacy = if personal_source {
                let otp = self.otp_config.read().expect("otp cfg lock");
                let spaces = self.spaces_runtime.state.read().expect("spaces lock");
                if !otp.enabled || spaces.work_safe ||
                    spaces.device_roles.get(&self.device_id().to_hex()) == Some(&DeviceSpaceRole::Work)
                {
                    return Ok(None);
                }
                Some((otp, spaces))
            } else {
                None
            };
            self.storage.insert_paste_inner(
                &rec,
                &[],
                &crate::storage::PasteSideIndex::default(),
                true,
                scope,
                &peers,
                browser_relay_key.as_deref(),
                cfg.dedup_window_secs,
                Some((resolved_space, false)),
            )?
        };
        let saved = match outcome {
            InsertOutcome::Inserted(r) | InsertOutcome::PromotedExisting(r) => r,
            _ => return Ok(None),
        };

        let _ = self.events.send(EngineEvent::LocalPasteCaptured(saved.clone()));
        self.queue_live_replica(peers);
        Ok(Some(saved))
    }

    /// A copy-only action marks the code used without applying a paste-time deletion preference.
    pub fn mark_otp_used(&self, item_id: Uuid) -> Result<bool, EngineError> {
        let mutation = PasteMutation::ConsumeOtp {
            item_id,
            consumed_at_ms: now_unix_ms(),
            hlc: self.clock.tick(),
        };
        let changed = self.storage.apply_mutation(&mutation, false)?;
        if changed {
            let _ = self.events.send(EngineEvent::ItemMutated(mutation));
            self.replica_wake.notify_one();
        }
        Ok(changed)
    }

    /// Consume a pasted OTP, applying explicit deletion or the configured paste policy.
    pub async fn consume_otp(
        self: &Arc<Self>,
        item_id: Uuid,
        burn: bool,
    ) -> Result<bool, EngineError> {
        let mut changed = self.mark_otp_used(item_id)?;
        if (burn || self.otp_config().burn_after_paste)
            && self.storage.get_item(item_id)?.is_some_and(|record| {
                record.expires_at_ms.is_some()
                    && !crate::otp::clipboard_otp_has_other_content(&record)
            })
            && self.delete_item(item_id, false).await?
        {
            changed = true;
        }
        Ok(changed)
    }

    /// Dismisses a false-positive or unwanted OTP classification across the Circle via CRDT `DismissOtp`.
    /// When `suppress_sender` is `true`, suppresses the recorded sender locally.
    pub async fn dismiss_otp(
        self: &Arc<Self>,
        item_id: Uuid,
        suppress_sender: bool,
    ) -> Result<bool, EngineError> {
        if suppress_sender {
            if let Some(sender) = self.storage.get_item(item_id)?
                .and_then(|existing| existing.otp_info)
                .and_then(|otp| otp.sender_label.or(otp.service_name))
            {
                let mut cfg = self.otp_config();
                cfg.add_suppressed_sender(&sender);
                self.set_otp_config(cfg)?;
            }
        }
        let mutation = PasteMutation::DismissOtp {
            item_id,
            hlc: self.clock.tick(),
        };
        let changed = self.storage.apply_mutation(&mutation, false)?;
        if changed {
            let _ = self.events.send(EngineEvent::ItemMutated(mutation));
            self.replica_wake.notify_one();
        }
        Ok(changed)
    }

    /// Lists all active, non-deleted, unexpired OTP items ordered by recency.
    pub fn list_active_otps(&self) -> Result<Vec<PasteRecord>, EngineError> {
        Ok(self.storage.list_active_otps()?)
    }

    /// Computes active (non-deleted, non-expired) item counts per [`SmartLens`].
    pub fn smart_lens_counts(&self) -> Result<HashMap<SmartLens, usize>, EngineError> {
        Ok(self.storage.count_summary()?.by_smart_lens)
    }

    /// Purges all items whose `expires_at_ms <= now` and emits `EngineEvent::ItemExpired` for each.
    pub fn purge_expired_items(&self) -> Result<Vec<(Uuid, bool)>, EngineError> {
        let now = now_unix_ms();
        self.expire_otp_badges(now)?;
        let Ok(_guard) = self.blob_lifecycle.try_write() else { return Ok(Vec::new()); };
        let gc = self.storage.purge_expired_items_with_blobs(now)?;
        let purged = gc.expired;
        self.notify_expired_items(&purged);
        self.delete_unreferenced_blobs(gc.orphaned)?;
        Ok(purged)
    }

    fn expire_otp_badges(&self, now: u64) -> Result<(), EngineError> {
        for item_id in self.storage.expired_otp_badges(now)? {
            let mutation = PasteMutation::DismissOtp {
                item_id,
                hlc: self.clock.tick(),
            };
            if self.storage.apply_mutation(&mutation, false)? {
                let _ = self.events.send(EngineEvent::ItemMutated(mutation));
                self.replica_wake.notify_one();
            }
        }
        Ok(())
    }

    fn notify_expired_items(&self, expired: &[(Uuid, bool)]) {
        for &(item_id, is_otp) in expired {
            let _ = self.events.send(EngineEvent::ItemExpired { item_id, is_otp });
        }
    }

    /// Starts (or restarts) the opt-in local-only IMAP email OTP watcher.
    pub fn start_imap_watcher(
        self: &Arc<Self>,
        mut config: ImapOtpConfig,
    ) -> Result<(), EngineError> {
        let mut watcher = self.imap_watcher.lock().expect("imap watcher lock");
        // The full Spaces view also reads Circle membership. Never nest that
        // lock under the watcher mutex.
        let work_safe = self.spaces_runtime.state.read().expect("spaces lock").work_safe;
        if !self.otp_config().enabled || work_safe
            || self.local_allowed_spaces() & unisync_protocol::SPACE_MASK_PERSONAL == 0
        {
            zeroize::Zeroize::zeroize(&mut config);
            return Err(EngineError::State("Mail codes are paused".into()));
        }
        if let Some(mut previous) = watcher.take() {
            previous.stop();
        }
        let eng = Arc::clone(self);
        let checkpoint = ImapCheckpoint::new(
            &config,
            self.storage.clone(),
            self.identity.db_master_key(),
        );
        let handle = spawn_imap_watcher_with_checkpoint(config, Some(checkpoint), move |input| {
            let eng = Arc::clone(&eng);
            async move {
                if eng.get_spaces_state().work_safe {
                    return false;
                }
                if eng.capture_otp(input).await.is_err() {
                    warn!("Failed to capture a mail code");
                    return false;
                }
                true
            }
        })?;
        *watcher = Some(handle);
        Ok(())
    }

    pub fn imap_watcher_running(&self) -> bool {
        self.imap_watcher_status().running
    }

    pub fn imap_watcher_status(&self) -> ImapWatcherStatus {
        self.imap_watcher.lock().expect("imap watcher lock").as_ref()
            .map(ImapOtpWatcherHandle::status).unwrap_or_default()
    }

    pub fn has_imap_watcher(&self) -> bool {
        self.imap_watcher.lock().expect("imap watcher lock").is_some()
    }

    /// Stops the local IMAP OTP watcher if running.
    pub fn stop_imap_watcher(&self) {
        if let Some(mut handle) = self.imap_watcher.lock().expect("imap watcher lock").take() {
            handle.stop();
        }
    }

    pub(super) fn resolve_origin_device_name(&self, origin: DeviceId) -> String {
        self.active_members()
            .into_iter()
            .find(|m| m.device_id == origin)
            .map(|m| m.device_name)
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| origin.to_hex().chars().take(8).collect())
    }

    pub(super) fn maybe_emit_remote_otp_event(&self, record: &PasteRecord) {
        if record.otp_info.is_none() || record.is_deleted {
            return;
        }
        if record
            .expires_at_ms
            .is_some_and(|exp| exp <= now_unix_ms())
        {
            return;
        }
        let origin_device_name = self.resolve_origin_device_name(record.origin_device_id);
        let _ = self.events.send(EngineEvent::OtpReceived {
            record: record.clone(),
            origin_device_name,
        });
    }

    /// Revokes a device from the Signed Device Circle, rotates the epoch secret key,
    /// drops its live connection immediately, and notifies all remaining circle members.
    pub async fn revoke_device(
        self: &Arc<Self>,
        target: DeviceId,
        reason: impl Into<String>,
    ) -> Result<(), EngineError> {
        // Sign on a copy; install only after the new epoch + rotated key are durably persisted.
        let (signed_epoch, circle_id, member_count) = {
            let mut guard = self.circle.write().expect("circle lock");
            let current = guard
                .as_ref()
                .ok_or_else(|| EngineError::State("no active circle".into()))?;
            let mut next = current.clone();
            let (ep, _secret) = next.revoke_member(&self.identity, target, reason)?;
            self.storage.save_circle_snapshot(next.snapshot())?;
            let info = (ep, next.circle_id(), next.active_members().len());
            *guard = Some(next);
            info
        };

        // Notify the revoked peer of the signed revocation epoch (WITHOUT the new epoch secret!)
        // so it cleanly resets its UI to solo mode, then immediately sever every session the
        // new head no longer authorizes.
        let target_link = self.peer_links.read().await.get(&target).cloned();
        if let Some(link) = target_link {
            self.send_and_await_delivery(
                &link,
                &WireMessage::CircleUpdate(signed_epoch.clone()),
                std::time::Duration::from_secs(2),
            )
            .await;
        }
        self.enforce_live_membership().await;

        let epoch_num = signed_epoch.body.epoch;
        self.broadcast_wire_message(&WireMessage::CircleUpdate(signed_epoch), false)
            .await;
        self.send_current_key_to_live_members().await;

        let _ = self.events.send(EngineEvent::CircleUpdated {
            circle_id,
            epoch: epoch_num,
            member_count,
        });
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Lazy On-Demand Remote File Pull (1 MiB chunks + BLAKE3 verification)
    // -------------------------------------------------------------------------

    /// Reads a verified, size-bounded blob from the cache or a local file reference.
    /// A miss never contacts a peer, so automatic previews can respect download policy.
    pub fn read_local_blob(
        &self,
        blob_hash: [u8; 32],
        expected_size: u64,
    ) -> Result<Option<Vec<u8>>, EngineError> {
        let _read = self.storage.protect_clipboard_read(ClipboardReadTarget::Blob(blob_hash));
        if expected_size > crate::blob_store::MAX_MEMORY_BLOB_BYTES {
            return Err(EngineError::State(
                "blob exceeds in-memory limit; fetch to a file".into(),
            ));
        }
        if let Ok(bytes) = self.blob_store.get_bytes_bounded(&blob_hash, expected_size) {
            if bytes.len() as u64 == expected_size {
                return Ok(Some(bytes));
            }
        }
        for path in self.storage.local_ref_paths(&blob_hash)? {
            use std::io::Read;
            if !path.is_file() {
                continue;
            }
            if let Ok(file) = std::fs::File::open(path) {
                let mut bytes = Vec::new();
                if file.take(expected_size + 1).read_to_end(&mut bytes).is_ok()
                    && bytes.len() as u64 == expected_size
                    && blake3::hash(&bytes).as_bytes() == &blob_hash
                {
                    return Ok(Some(bytes));
                }
            }
        }
        Ok(None)
    }

    /// Fetches a remote blob lazily in 1 MiB chunks from the fastest connected peer,
    /// verifies its BLAKE3 digest, caches it encrypted locally, and returns the verified bytes.
    pub async fn pull_remote_blob(
        self: &Arc<Self>,
        item_id: Uuid,
        blob_hash: [u8; 32],
        expected_size: u64,
        preferred_peer: Option<DeviceId>,
    ) -> Result<Vec<u8>, EngineError> {
        let read = self.storage.protect_clipboard_read(ClipboardReadTarget::Item(item_id));
        let local_read = Arc::clone(&read);
        let eng_local = Arc::clone(self);
        if let Some(bytes) = tokio::task::spawn_blocking(move || {
            let _read = local_read;
            eng_local.read_local_blob(blob_hash, expected_size)
        })
        .await
        .map_err(|e| EngineError::State(e.to_string()))??
        {
            return Ok(bytes);
        }

        // Choose candidate peers ordered by preference & transport tier (LAN -> MeshVPN -> iroh)
        let candidates = self.blob_candidates(preferred_peer).await;
        let mut last_err = None;
        for peer in candidates {
            let link = match self.transfer_link(peer).await {
                Ok(link) => link,
                Err(reason) => {
                    last_err = Some(EngineError::State(reason));
                    continue;
                }
            };
            match self
                .pull_blob_from_link(&link, item_id, blob_hash, expected_size)
                .await
            {
                Ok(bytes) => {
                    // Cache encrypted locally if under ref_threshold (offloaded off async worker).
                    if (bytes.len() as u64) <= self.blob_store.ref_threshold() {
                        let store = self.blob_store.clone();
                        let bytes_for_cache = bytes.clone();
                        let _ = tokio::task::spawn_blocking(move || store.put_bytes(&bytes_for_cache))
                            .await;
                    }
                    return Ok(bytes);
                }
                Err(e) => last_err = Some(e),
            }
        }

        Err(last_err.unwrap_or_else(|| BlobError::NotFound(hex::encode(blob_hash)).into()))
    }

    fn decode_file_manifest(manifest_bytes: &[u8], expected_total: u64) -> Result<Vec<FileEntry>, EngineError> {
        let entries: Vec<FileEntry> = ciborium::from_reader(manifest_bytes)
            .map_err(|e| EngineError::State(format!("invalid spilled manifest: {e}")))?;
        // The automatic download decision used the advertised total. Verify it
        // before requesting any file from a separately fetched manifest.
        let total = entries
            .iter()
            .filter(|entry| !entry.is_dir)
            .try_fold(0u64, |sum, entry| sum.checked_add(entry.size_bytes));
        if total != Some(expected_total) {
            return Err(EngineError::State("spilled manifest size mismatch".into()));
        }
        for entry in &entries {
            unisync_protocol::validate_clipboard_relative_path(&entry.relative_path).map_err(EngineError::State)?;
        }
        Ok(entries)
    }

    /// Only read manifests already on this device. Opening a preview must not stage a whole bundle.
    fn cached_file_entries<'a>(&self, record: &'a PasteRecord) -> Option<std::borrow::Cow<'a, [FileEntry]>> {
        let blob = record.representations.iter()
            .find(|r| r.rep_type == PasteType::File && r.mime_type != SPILLED_MANIFEST_MIME)?
            .blob_ref.as_ref()?;
        let Some(manifest) = clipboard_download::spilled_manifest(record).ok()? else {
            return Some(std::borrow::Cow::Borrowed(&blob.file_manifest));
        };
        if !blob.file_manifest.is_empty() {
            return None;
        }
        let bytes = self.read_local_blob(manifest.blob_hash, manifest.total_size_bytes).ok()??;
        Self::decode_file_manifest(&bytes, blob.total_size_bytes).ok().map(std::borrow::Cow::Owned)
    }

    /// Keep spilled manifests out of history rows and return only the requested image names.
    pub fn file_image_page(
        &self,
        record: &PasteRecord,
        offset: usize,
        limit: usize,
    ) -> Result<FileImagePage, String> {
        let manifest = self.cached_file_entries(record).ok_or("Download the files to preview them")?;
        let mut page = FileImagePage { total: 0, entries: Vec::new() };
        for (index, entry) in manifest.iter().enumerate() {
            if entry.is_dir || !entry.relative_path.rsplit_once('.').is_some_and(|(_, ext)| {
                matches!(ext.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "gif" | "bmp" | "tif" | "tiff" | "webp")
            }) {
                continue;
            }
            if page.total >= offset && page.entries.len() < limit.min(12) {
                page.entries.push(FileImage {
                    index,
                    relative_path: entry.relative_path.clone(),
                    size_bytes: entry.size_bytes,
                });
            }
            page.total += 1;
        }
        Ok(page)
    }

    /// Resolve by manifest index so clients never specify a filesystem path or a blob hash.
    pub fn file_component(&self, record: &PasteRecord, index: usize) -> Option<([u8; 32], u64)> {
        let entries = self.cached_file_entries(record)?;
        if entries.is_empty() && index == 0 && clipboard_download::spilled_manifest(record).ok()?.is_none() {
            let blob = record.representations.iter()
                .find(|r| r.rep_type == PasteType::File)?.blob_ref.as_ref()?;
            return Some((blob.blob_hash, blob.total_size_bytes));
        }
        let entry = entries.get(index)?;
        (!entry.is_dir).then_some((entry.blake3, entry.size_bytes))
    }

    /// Materialize a complete clipboard selection. Only return its top-level paths once
    /// every component has been verified. Each invocation owns its staging directory.
    pub async fn stage_file_bundle(
        self: &Arc<Self>,
        record: &PasteRecord,
        root: &Path,
    ) -> Result<Vec<PathBuf>, EngineError> {
        let _read = self.storage.protect_clipboard_read(ClipboardReadTarget::Item(record.id));
        let blob = record
            .representations
            .iter()
            .find(|r| r.rep_type == PasteType::File && r.mime_type != SPILLED_MANIFEST_MIME)
            .and_then(|r| r.blob_ref.as_ref())
            .ok_or_else(|| EngineError::State("missing file representation".into()))?;
        let spilled_manifest_ref = clipboard_download::spilled_manifest(record)
            .map_err(|reason| EngineError::State(reason.into()))?;

        // Resolve manifest entries: inline or pulled from spilled CBOR manifest blob.
        let resolved_manifest: Vec<FileEntry> = if !blob.file_manifest.is_empty() {
            blob.file_manifest.clone()
        } else if let Some(mref) = spilled_manifest_ref {
            let manifest_bytes = self
                .pull_remote_blob(
                    record.id,
                    mref.blob_hash,
                    mref.total_size_bytes,
                    Some(record.origin_device_id),
                )
                .await?;
            Self::decode_file_manifest(&manifest_bytes, blob.total_size_bytes)?
        } else {
            Vec::new()
        };

        std::fs::create_dir_all(root)?;
        self.register_staging_root(root);
        let stage = root.join(Uuid::new_v4().to_string());
        std::fs::create_dir(&stage)?;
        let result = async {
            let mut roots = Vec::new();
            let mut seen = std::collections::HashSet::new();
            let mut files = Vec::new();
            let mut child_hashes = Vec::new();
            if resolved_manifest.is_empty() {
                let name = blob.file_name.as_deref().unwrap_or("file.bin");
                unisync_protocol::validate_clipboard_relative_path(name).map_err(EngineError::State)?;
                let path = join_relative_path(&stage, name);
                self.pull_remote_blob_to_path(
                    record.id,
                    blob.blob_hash,
                    blob.total_size_bytes,
                    Some(record.origin_device_id),
                    &path,
                )
                .await?;
                files.push((blob.blob_hash, path.clone()));
                roots.push(path);
            }
            for entry in &resolved_manifest {
                unisync_protocol::validate_clipboard_relative_path(&entry.relative_path).map_err(EngineError::State)?;
                let path = join_relative_path(&stage, &entry.relative_path);
                if entry.is_dir {
                    std::fs::create_dir_all(&path)?;
                } else {
                    if path.exists() {
                        return Err(EngineError::State("duplicate manifest path".into()));
                    }
                    self.pull_remote_blob_to_path(
                        record.id,
                        entry.blake3,
                        entry.size_bytes,
                        Some(record.origin_device_id),
                        &path,
                    )
                    .await?;
                    files.push((entry.blake3, path));
                    child_hashes.push(entry.blake3);
                }
                let top = join_relative_path(&stage, entry.relative_path.split('/').next().unwrap());
                if seen.insert(top.clone()) {
                    roots.push(top);
                }
            }
            if spilled_manifest_ref.is_some() && !child_hashes.is_empty() {
                self.storage.index_manifest_hashes(record.id, &child_hashes)?;
            }
            self.storage.remember_components(record.id, &files)?;
            if record.origin_device_id != self.device_id() {
                for (_, path) in &files {
                    self.note_staged_remote_path(path);
                }
                for top in &roots {
                    self.note_staged_remote_path(top);
                }
            }
            Ok(roots)
        }
        .await;
        if result.is_err() {
            let _ = std::fs::remove_dir_all(&stage);
        }
        result
    }

    pub fn bundle_available(&self, blob: &BlobRef) -> bool {
        let available = |hash: &[u8; 32]| {
            self.blob_store.has_blob(hash)
                || self
                    .storage
                    .find_local_ref_path(hash)
                    .ok()
                    .flatten()
                    .is_some_and(|p| p.is_file())
        };
        if blob.file_manifest.is_empty() {
            if available(&blob.blob_hash) {
                return true;
            }
            if let Ok(hashes) = self.storage.manifest_hashes_for_bundle(&blob.blob_hash) {
                if !hashes.is_empty() {
                    return hashes.iter().all(available);
                }
            }
            return false;
        }
        blob.file_manifest
            .iter()
            .all(|entry| entry.is_dir || available(&entry.blake3))
    }

    /// Streams a remote blob of ANY size directly to `dest_path` in constant RAM (< 2 MiB),
    /// verifying its BLAKE3-256 digest before atomically committing the destination file.
    pub async fn pull_remote_blob_to_path(
        self: &Arc<Self>,
        item_id: Uuid,
        blob_hash: [u8; 32],
        expected_size: u64,
        preferred_peer: Option<DeviceId>,
        dest_path: impl AsRef<Path>,
    ) -> Result<PathBuf, EngineError> {
        let read = self.storage.protect_clipboard_read(ClipboardReadTarget::Item(item_id));
        let dest = dest_path.as_ref().to_path_buf();
        if self.blob_store.has_blob(&blob_hash) {
            let store = self.blob_store.clone();
            let dest_clone = dest.clone();
            let local_read = Arc::clone(&read);
            if let Ok(Ok(path)) = tokio::task::spawn_blocking(move || {
                let _read = local_read;
                store.materialize_sized(&blob_hash, expected_size, &dest_clone)
            })
            .await
            {
                return Ok(path);
            }
        }
        let local_paths = self.storage.local_ref_paths(&blob_hash)?;
        if !local_paths.is_empty() {
            let dest_clone = dest.clone();
            let local_read = Arc::clone(&read);
            if let Ok(Some(path)) = tokio::task::spawn_blocking(move || {
                use std::io::Read;
                let _read = local_read;
                for path in local_paths {
                    let verified_copy = || -> Result<PathBuf, BlobError> {
                        let mut file = std::fs::File::open(&path)?;
                        let mut output =
                            FileChunkAssembler::new(blob_hash, expected_size, &dest_clone)?;
                        let mut buf = vec![0; FILE_CHUNK_SIZE];
                        let mut offset = 0;
                        loop {
                            let n = file.read(&mut buf)?;
                            if n == 0 {
                                break;
                            }
                            output.push_chunk(offset, &buf[..n])?;
                            offset += n as u64;
                        }
                        output.finalize_and_verify()
                    };
                    if let Ok(out) = verified_copy() {
                        return Some(out);
                    }
                }
                None
            })
            .await
            {
                return Ok(path);
            }
        }

        let name = format!("{item_id}-{}.part", hex::encode(blob_hash));
        let lock = {
            let mut resumes = self.attachment_resumes.lock().expect("attachment resumes lock");
            resumes.retain(|_, (lock, _)| lock.strong_count() > 0);
            if let Some(lock) = resumes.get(&name).and_then(|(lock, _)| lock.upgrade()) {
                lock
            } else {
                let lock = Arc::new(tokio::sync::Mutex::new(()));
                resumes.insert(name.clone(), (Arc::downgrade(&lock), expected_size));
                lock
            }
        };
        let resume_guard = Arc::new(lock.lock_owned().await);
        let (partials, budget) = {
            let config = self.config.read().expect("cfg lock");
            (config.data_dir.join("clipboard-partials"), config.max_storage_bytes)
        };
        let partial = if expected_size <= budget {
            let held = Arc::clone(&resume_guard);
            let resumes = Arc::clone(&self.attachment_resumes);
            tokio::task::spawn_blocking(move || {
                let _held = held;
                let resumes = resumes.lock().expect("attachment resumes lock");
                prepare_clipboard_partial(&partials, &name, expected_size, budget, &resumes)
            }).await.map_err(|error| EngineError::State(error.to_string()))??
        } else {
            None
        };
        let candidates = self.blob_candidates(preferred_peer).await;
        let mut last_err = None;
        for peer in candidates {
            let link = match self.transfer_link(peer).await {
                Ok(link) => link,
                Err(reason) => {
                    last_err = Some(EngineError::State(reason));
                    continue;
                }
            };
            match self
                .pull_blob_from_link_to_path(&link, item_id, blob_hash, expected_size, &dest, partial.as_deref(), &resume_guard)
                .await
            {
                Ok(path) => return Ok(path),
                Err(e) => last_err = Some(e),
            }
        }

        Err(last_err.unwrap_or_else(|| BlobError::NotFound(hex::encode(blob_hash)).into()))
    }

    #[allow(clippy::too_many_arguments)]
    async fn pull_blob_from_link_to_path(
        &self,
        link: &ActivePeerLink,
        item_id: Uuid,
        blob_hash: [u8; 32],
        expected_size: u64,
        dest: &Path,
        partial: Option<&Path>,
        resume_guard: &Arc<tokio::sync::OwnedMutexGuard<()>>,
    ) -> Result<PathBuf, EngineError> {
        let dest = dest.to_path_buf();
        let partial = partial.map(Path::to_path_buf);
        let guard = Arc::clone(resume_guard);
        let mut assembler = tokio::task::spawn_blocking(move || {
            let _guard = guard;
            if let Some(path) = partial {
                FileChunkAssembler::resume(blob_hash, expected_size, dest, path)
            } else {
                FileChunkAssembler::new(blob_hash, expected_size, dest)
            }
        }).await.map_err(|error| EngineError::State(error.to_string()))??;
        while assembler.written() < expected_size {
            let offset = assembler.written();
            let next = offset.saturating_add(FILE_CHUNK_SIZE as u64);
            let (first, second) = tokio::join!(
                self.read_blob_chunk(link, item_id, blob_hash, offset, expected_size),
                async {
                    if next < expected_size {
                        self.read_blob_chunk(link, item_id, blob_hash, next, expected_size).await.map(Some)
                    } else {
                        Ok(None)
                    }
                }
            );
            let (first, _) = first?;
            let guard = Arc::clone(resume_guard);
            assembler = tokio::task::spawn_blocking(move || -> Result<FileChunkAssembler, EngineError> {
                let _guard = guard;
                assembler.push_chunk(offset, &first)?;
                if let Some((second, _)) = second? {
                    assembler.push_chunk(next, &second)?;
                }
                Ok(assembler)
            }).await.map_err(|error| EngineError::State(error.to_string()))??;
        }
        let guard = Arc::clone(resume_guard);
        Ok(tokio::task::spawn_blocking(move || {
            let _guard = guard;
            assembler.finalize_and_verify()
        }).await.map_err(|error| EngineError::State(error.to_string()))??)
    }

    // -------------------------------------------------------------------------
    // Direct Unlimited-Size File & Folder Transfer (SendAnywhere / LocalSend)
    // -------------------------------------------------------------------------

    /// Initiates a direct E2EE streaming file/folder transfer of ANY size to a connected Circle peer.
    /// Returns immediately with the `Offered` [`TransferSnapshot`]; streaming runs asynchronously
    /// with live throttled [`EngineEvent::FileTransferUpdated`] progress events.
    pub async fn send_files_to_peer(
        self: &Arc<Self>,
        peer_id: DeviceId,
        paths: Vec<PathBuf>,
        note: Option<String>,
    ) -> Result<TransferSnapshot, EngineError> {
        self.send_files_with_id(Uuid::now_v7(), peer_id, paths, note, None).await
    }

    /// Send originals through the file transport without changing clipboard sync settings.
    /// The source identities remain local and are retained across transfer retries.
    pub async fn send_clip_files_to_peer(
        self: &Arc<Self>,
        peer_id: DeviceId,
        paths: Vec<PathBuf>,
        note: Option<String>,
        item_ids: Vec<Uuid>,
    ) -> Result<TransferSnapshot, EngineError> {
        self.send_files_with_id(Uuid::now_v7(), peer_id, paths, note, Some(item_ids)).await
    }

    /// A bridge may reserve a fresh ID before starting its worker so it can
    /// reconcile a journaled offer even if the worker's reply is interrupted.
    pub async fn send_files_with_id(
        self: &Arc<Self>,
        transfer_id: Uuid,
        peer_id: DeviceId,
        paths: Vec<PathBuf>,
        note: Option<String>,
        source_clips: Option<Vec<Uuid>>,
    ) -> Result<TransferSnapshot, EngineError> {
        if source_clips.as_ref().is_some_and(|ids| ids.is_empty() || paths.len() < ids.len()) {
            return Err(EngineError::State("Incomplete selection of clip files".into()));
        }
        let item_ids = source_clips.unwrap_or_default();
        if paths.is_empty() {
            return Err(EngineError::State("no files or folders selected to send".into()));
        }
        // Cover the interval before the offer is registered, including the
        // connection attempt and potentially slow verification of original bytes.
        let preparing: Vec<_> = item_ids.iter()
            .map(|&id| self.storage.protect_clipboard_read(ClipboardReadTarget::Sharing(id)))
            .collect();
        let peer_name = self
            .active_members()
            .into_iter()
            .find(|m| m.device_id == peer_id)
            .map(|m| m.device_name)
            .ok_or(NetworkError::UntrustedPeer(peer_id))?;

        self.ensure_connected(peer_id).await?;

        if !item_ids.is_empty() {
            let link = self.transfer_link(peer_id).await.map_err(EngineError::State)?;
            self.check_clip_file_access(peer_id, link.supports_spaces, &item_ids)?;
        }
        let engine = Arc::clone(self);
        let (manifest, item_ids) = tokio::task::spawn_blocking(move || {
            let manifest = collect_transfer_manifest(&paths)?;
            if !item_ids.is_empty() {
                engine.verify_clip_export(&item_ids, &manifest)?;
            }
            Ok::<_, EngineError>((manifest, item_ids))
        })
        .await
        .map_err(|e| EngineError::State(e.to_string()))??;
        let entries = manifest.entries;
        let source_map = manifest.sources;
        let total_bytes = manifest.total_bytes;
        let note_with_skips = crate::transfer::append_transfer_note(
            note.clone(),
            &format!("{} items skipped. Examples", manifest.skipped_count),
            &manifest.skipped,
        );

        if entries.is_empty() {
            return Err(EngineError::State(format!("no readable files or folders found. {}", manifest.skipped.join(", "))));
        }

        let now = now_unix_ms();
        let total_files = entries.iter().filter(|e| !e.is_dir).count() as u32;
        let snapshot = TransferSnapshot {
            transfer_id,
            direction: TransferDirection::Outgoing,
            peer_device_id: peer_id,
            peer_device_name: peer_name,
            entries: entries.clone(),
            total_files,
            completed_files: 0,
            total_bytes,
            transferred_bytes: 0,
            bytes_per_sec: 0,
            eta_secs: None,
            current_file: None,
            status: TransferStatus::Offered,
            note: note_with_skips,
            save_dir: None,
            saved_paths: Vec::new(),
            error: None,
            created_at_ms: now,
            updated_at_ms: now,
        };

        let (resp_tx, resp_rx) = oneshot::channel();
        let (cancel_flag, cancel_notify) = self
            .transfers
            .insert_outgoing_offer(snapshot.clone(), source_map, resp_tx, note.clone(), item_ids)?;
        drop(preparing);
        self.emit_transfer_updated(snapshot.clone());

        let sender_name = self.local_profile().device_name;
        let offer = WireMessage::FileTransferOffer {
            transfer_id,
            sender_device_id: self.device_id(),
            sender_device_name: sender_name,
            entries: entries.clone(),
            total_bytes,
            note,
            created_at_ms: now,
        };

        let mut permanent_error = None;
        let mut offer_delivered = false;
        for attempt in 0..3 {
            if cancel_flag.load(Ordering::Acquire) {
                break;
            }
            match self.send_offer_once(peer_id, &offer, transfer_id).await {
                OfferSendOutcome::ConfirmedPending => {
                    self.transfers.mark_offer_confirmed(transfer_id);
                    offer_delivered = true;
                    break;
                }
                OfferSendOutcome::Decision(decision) => {
                    self.transfers.mark_offer_confirmed(transfer_id);
                    self.transfers.deliver_offer_response(transfer_id, decision);
                    offer_delivered = true;
                    break;
                }
                OfferSendOutcome::Unconfirmed => {
                    // Legacy peer or superseded link drop: keep `offer_confirmed = false` so the
                    // worker can verify receipt via `FileTransferQuery` and safely re-offer if needed.
                    offer_delivered = true;
                    break;
                }
                OfferSendOutcome::PermanentError(reason) => {
                    permanent_error = Some(reason);
                    break;
                }
                OfferSendOutcome::TransientError => {}
            }
            if attempt < 2 {
                tokio::select! {
                    biased;
                    _ = crate::transfer::wait_cancelled(&cancel_flag, Some(&cancel_notify)) => break,
                    _ = tokio::time::sleep(std::time::Duration::from_millis(250)) => {}
                }
            }
        }
        if let Some(reason) = permanent_error {
            if let Some(failed) = self.transfers.update_state(transfer_id, |st| {
                st.snapshot.status = TransferStatus::Failed;
                st.snapshot.error = Some(reason.clone());
            }) {
                self.emit_transfer_updated(failed);
            }
            return Err(EngineError::State(reason));
        }
        if !offer_delivered && !self.transfers.is_authorized_transfer(transfer_id) {
            let reason = "transfer peer is no longer authorized".to_owned();
            if let Some(failed) = self.transfers.update_state(transfer_id, |st| {
                st.snapshot.status = TransferStatus::Failed;
                st.snapshot.error = Some(reason.clone());
            }) {
                self.emit_transfer_updated(failed);
            }
            return Err(EngineError::State(reason));
        }

        // Spawn async sender worker. If the initial offer send hit transient transport drops
        // after journaling, start in recovering mode so it immediately re-verifies/re-offers
        // as soon as the link recovers or `on_peer_ready` fires.
        let eng = self.clone();
        let mut stop = self.shutdown_tx.subscribe();
        tokio::spawn(async move {
            tokio::select! {
                _ = stop.recv() => {},
                _ = eng.run_outgoing_transfer_worker(
                    transfer_id,
                    peer_id,
                    entries,
                    cancel_flag,
                    cancel_notify,
                    resp_rx,
                    !offer_delivered,
                ) => {}
            }
        });

        Ok(snapshot)
    }

    /// Retries a previously failed outgoing direct file transfer, resuming from any
    /// partial bytes already verified on the recipient.
    pub async fn retry_transfer(
        self: &Arc<Self>,
        transfer_id: Uuid,
    ) -> Result<TransferSnapshot, EngineError> {
        let existing = self
            .transfers
            .get_snapshot(transfer_id)
            .ok_or_else(|| EngineError::State("transfer not found".into()))?;
        if existing.direction != TransferDirection::Outgoing {
            return Err(EngineError::State(
                "only outgoing transfers can be retried from the sender".into(),
            ));
        }
        if existing.status != TransferStatus::Failed {
            return Err(EngineError::State(
                "transfer is not in a failed state".into(),
            ));
        }
        let peer_id = existing.peer_device_id;

        // Verify peer connectivity BEFORE transitioning `Failed -> Offered` so an offline
        // peer never leaves the transfer stranded in `Offered` without a worker.
        self.ensure_connected(peer_id).await?;

        let ((snapshot, cancel_flag, cancel_notify, resp_rx), offer_confirmed, offer_note) =
            match self.transfers.prepare_retry(transfer_id) {
                Ok(retry) => retry,
                Err(error) => {
                    // Connecting can itself resume an accepted transfer. Let
                    // that worker keep the checkpoint and report its state.
                    if let Some(active) = self.get_transfer(transfer_id).filter(|t| matches!(
                        t.status, TransferStatus::Offered | TransferStatus::Transferring | TransferStatus::Completed
                    )) {
                        return Ok(active);
                    }
                    return Err(EngineError::State(error));
                }
            };
        if snapshot.transfer_id != transfer_id {
            if let Some(withdrawn) = self.transfers.get_snapshot(transfer_id) {
                self.emit_transfer_updated(withdrawn);
            }
        }
        let transfer_id = snapshot.transfer_id;
        self.emit_transfer_updated(snapshot.clone());

        // Re-deliver offer only if the receiver has not already accepted/confirmed it.
        if !offer_confirmed {
            let offer = WireMessage::FileTransferOffer {
                transfer_id,
                sender_device_id: self.device_id(),
                sender_device_name: self.local_profile().device_name,
                entries: snapshot.entries.clone(),
                total_bytes: snapshot.total_bytes,
                note: offer_note,
                created_at_ms: snapshot.created_at_ms,
            };
            match self.send_offer_once(peer_id, &offer, transfer_id).await {
                OfferSendOutcome::ConfirmedPending => {
                    self.transfers.mark_offer_confirmed(transfer_id);
                }
                OfferSendOutcome::Decision(decision) => {
                    self.transfers.mark_offer_confirmed(transfer_id);
                    self.transfers.deliver_offer_response(transfer_id, decision);
                }
                OfferSendOutcome::PermanentError(reason) => {
                    if let Some(failed) = self.transfers.update_state(transfer_id, |st| {
                        st.snapshot.status = TransferStatus::Failed;
                        st.snapshot.error = Some(reason.clone());
                    }) {
                        self.emit_transfer_updated(failed);
                    }
                    return Err(EngineError::State(reason));
                }
                OfferSendOutcome::Unconfirmed | OfferSendOutcome::TransientError => {}
            }
        }

        let eng = self.clone();
        let entries = snapshot.entries.clone();
        let mut stop = self.shutdown_tx.subscribe();
        tokio::spawn(async move {
            tokio::select! {
                _ = stop.recv() => {},
                _ = eng.run_outgoing_transfer_worker(
                    transfer_id,
                    peer_id,
                    entries,
                    cancel_flag,
                    cancel_notify,
                    resp_rx,
                    true,
                ) => {}
            }
        });

        Ok(snapshot)
    }

    /// Sends files and folders to connected Circle devices in recipient order.
    pub async fn send_files_to_peers(
        self: &Arc<Self>,
        peer_ids: Vec<DeviceId>,
        paths: Vec<PathBuf>,
        note: Option<String>,
    ) -> Result<Vec<TransferSnapshot>, EngineError> {
        let mut snapshots = Vec::new();
        let mut error = EngineError::State("no recipients provided".into());
        for (_, result) in self.send_files_with_results(peer_ids, paths, note).await {
            match result {
                Ok(snapshot) => snapshots.push(snapshot),
                Err(e) => error = e,
            }
        }
        if snapshots.is_empty() {
            Err(error)
        } else {
            Ok(snapshots)
        }
    }

    pub async fn send_files_with_results(
        self: &Arc<Self>,
        peer_ids: Vec<DeviceId>,
        paths: Vec<PathBuf>,
        note: Option<String>,
    ) -> Vec<(DeviceId, Result<TransferSnapshot, EngineError>)> {
        let mut results = Vec::with_capacity(peer_ids.len());
        for peer in peer_ids {
            let outcome = self
                .send_files_to_peer(peer, paths.clone(), note.clone())
                .await;
            results.push((peer, outcome));
        }
        results
    }

    async fn blob_candidates(&self, preferred: Option<DeviceId>) -> Vec<DeviceId> {
        let mut links: Vec<_> = self
            .peer_links
            .read()
            .await
            .values()
            .map(|link| (link.tier, link.device_id))
            .collect();
        links.sort_by_key(|(tier, id)| (Some(*id) != preferred, *tier));
        let mut peers: Vec<_> = links.into_iter().map(|(_, id)| id).collect();
        // Retry the origin after surviving replicas. Resolve its link afresh for each
        // attempt so a connection replaced during a chunk request can be used.
        if let Some(origin) = preferred.filter(|id| *id != self.device_id()) {
            peers.push(origin);
        }
        peers
    }

    async fn transfer_link(self: &Arc<Self>, peer: DeviceId) -> Result<ActivePeerLink, String> {
        self.ensure_connected(peer).await.map_err(|e| e.to_string())?;
        self.peer_links
            .read()
            .await
            .get(&peer)
            .cloned()
            .ok_or_else(|| "peer disconnected".into())
    }

    async fn query_transfer(
        self: &Arc<Self>,
        peer: DeviceId,
        transfer_id: Uuid,
        file_index: Option<u32>,
    ) -> Result<WireMessage, String> {
        // A simultaneous dial can supersede the transport between looking it
        // up and reading the reply. Querying receiver state is idempotent.
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            let request = WireMessage::FileTransferQuery { transfer_id, file_index };
            for attempt in 0..2 {
                let link = self.transfer_link(peer).await?;
                let result = async {
                    let (mut send, mut recv) = self.open_bi_on_link(&link).await?;
                    send.write_wire(&request).await?;
                    send.finish().await;
                    recv.read_wire().await?.ok_or_else(|| NetworkError::Quic("missing transfer checkpoint".into()))
                }.await;
                match result {
                    Ok(reply) => return Ok(reply),
                    Err(e) if attempt == 1 => return Err(e.to_string()),
                    Err(_) => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
                }
            }
            unreachable!()
        })
        .await
        .map_err(|_| "transfer checkpoint timed out".to_string())?
    }

    fn check_outgoing_sources(&self, transfer_id: Uuid, link: &ActivePeerLink) -> Result<(), String> {
        let items = self.transfers.source_items(transfer_id)
            .ok_or_else(|| "Transfer is no longer available".to_string())?;
        self.check_clip_file_access(link.device_id, link.supports_spaces, &items)
            .map_err(|e| e.to_string())
    }

    async fn send_offer_once(
        self: &Arc<Self>,
        peer_id: DeviceId,
        offer: &WireMessage,
        transfer_id: Uuid,
    ) -> OfferSendOutcome {
        let link = match self.transfer_link(peer_id).await {
            Ok(link) => link,
            Err(_) => return OfferSendOutcome::TransientError,
        };
        let (mut send, mut recv) = match self.open_bi_on_link(&link).await {
            Ok(pair) => pair,
            Err(_) => return OfferSendOutcome::TransientError,
        };
        if let Err(reason) = self.check_outgoing_sources(transfer_id, &link) {
            return OfferSendOutcome::PermanentError(reason);
        }
        send.set_priority(crate::transfer::STREAM_PRIORITY_URGENT);
        if let Err(error) = send.write_wire(offer).await {
            return match error {
                NetworkError::Protocol(unisync_protocol::ProtocolError::FrameTooLarge { .. }) => {
                    OfferSendOutcome::PermanentError(
                        "This folder has too many or too-long paths for one offer. Send it in smaller groups."
                            .to_owned(),
                    )
                }
                _ => OfferSendOutcome::TransientError,
            };
        }
        send.finish().await;
        match recv.read_wire().await {
            Ok(Some(WireMessage::FileTransferAck {
                transfer_id: id,
                file_index: None,
                ok: true,
                ..
            })) if id == transfer_id => OfferSendOutcome::ConfirmedPending,
            Ok(Some(WireMessage::FileTransferResponse {
                transfer_id: id,
                accepted,
                reason,
                resume_offsets,
            })) if id == transfer_id => OfferSendOutcome::Decision(OfferDecision {
                accepted,
                reason,
                resume_offsets,
            }),
            // Once the offer has been written, a lost reply is ambiguous.
            // The worker queries receipt state before considering another offer.
            _ => OfferSendOutcome::Unconfirmed,
        }
    }

    fn resume_peer_transfers(self: &Arc<Self>, peer: DeviceId) {
        let (workers, expired) = self.transfers.recovered_workers(peer);
        for snapshot in expired {
            self.emit_transfer_updated(snapshot);
        }
        for (snapshot, flag, notify, rx) in workers {
            self.emit_transfer_updated(snapshot.clone());
            let engine = self.clone();
            let mut stop = self.shutdown_tx.subscribe();
            tokio::spawn(async move {
                tokio::select! {
                    _ = stop.recv() => {},
                    _ = engine.run_outgoing_transfer_worker(
                        snapshot.transfer_id,
                        peer,
                        snapshot.entries,
                        flag,
                        notify,
                        rx,
                        true,
                    ) => {}
                }
            });
        }
        let cancellations = self.transfers.pending_withdrawals(peer);
        if !cancellations.is_empty() {
            let engine = Arc::clone(self);
            let mut stop = self.shutdown_tx.subscribe();
            tokio::spawn(async move {
                for id in cancellations {
                    tokio::select! {
                        _ = stop.recv() => break,
                        _ = engine.deliver_withdrawal(peer, id, None) => {}
                    }
                }
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_outgoing_transfer_worker(
        self: &Arc<Self>,
        transfer_id: Uuid,
        peer_id: DeviceId,
        entries: Vec<unisync_protocol::TransferFileEntry>,
        cancel_flag: Arc<std::sync::atomic::AtomicBool>,
        cancel_notify: Arc<Notify>,
        resp_rx: oneshot::Receiver<OfferDecision>,
        recovering: bool,
    ) {
        let mut resp_rx = resp_rx;
        let peer_wake = self
            .transfers
            .peer_wake(transfer_id)
            .unwrap_or_else(|| Arc::new(Notify::new()));
        let remaining_wait = self.transfers.remaining_offer_wait(transfer_id);
        let decision = if remaining_wait.is_zero() {
            Err(WorkerDecisionAbort::TimedOut)
        } else {
            let deadline = tokio::time::Instant::now() + remaining_wait;
            let wait_result = tokio::time::timeout_at(deadline, async {
                let mut check_now = recovering;
                let mut reoffer_attempts_since_wake: u32 = 0;
                let mut total_unconfirmed_reoffers: u32 = 0;
                let mut transient_reoffer_failures: u32 = 0;
                let mut next_reoffer_at = tokio::time::Instant::now();
                loop {
                    match resp_rx.try_recv() {
                        Ok(decision) => return Ok(decision),
                        Err(oneshot::error::TryRecvError::Closed) => {
                            return Err(WorkerDecisionAbort::Cancelled);
                        }
                        Err(oneshot::error::TryRecvError::Empty) => {}
                    }
                    if cancel_flag.load(Ordering::Acquire) {
                        return Err(WorkerDecisionAbort::Cancelled);
                    }
                    if check_now {
                        check_now = false;
                    } else {
                        tokio::select! {
                            biased;
                            decision = &mut resp_rx => {
                                return decision.map_err(|_| WorkerDecisionAbort::Cancelled);
                            }
                            _ = crate::transfer::wait_cancelled(&cancel_flag, Some(&cancel_notify)) => {
                                return Err(WorkerDecisionAbort::Cancelled);
                            }
                            _ = peer_wake.notified() => {
                                reoffer_attempts_since_wake = 0;
                                transient_reoffer_failures = 0;
                                next_reoffer_at = tokio::time::Instant::now();
                            }
                            _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => {}
                        }
                    }

                    let query_outcome = tokio::select! {
                        biased;
                        decision = &mut resp_rx => {
                            return decision.map_err(|_| WorkerDecisionAbort::Cancelled);
                        }
                        _ = crate::transfer::wait_cancelled(&cancel_flag, Some(&cancel_notify)) => {
                            return Err(WorkerDecisionAbort::Cancelled);
                        }
                        res = self.query_transfer(peer_id, transfer_id, None) => res,
                    };

                    match query_outcome {
                        Ok(WireMessage::FileTransferResponse {
                            transfer_id: id,
                            accepted,
                            reason,
                            resume_offsets,
                        }) if id == transfer_id => {
                            self.transfers.mark_offer_confirmed(transfer_id);
                            return Ok(OfferDecision {
                                accepted,
                                reason,
                                resume_offsets,
                            });
                        }
                        Ok(WireMessage::FileTransferAck {
                            transfer_id: id,
                            file_index: None,
                            ok: true,
                            ..
                        }) if id == transfer_id => {
                            self.transfers.mark_offer_confirmed(transfer_id);
                            transient_reoffer_failures = 0;
                        }
                        Ok(WireMessage::FileTransferAck {
                            transfer_id: id,
                            file_index: None,
                            ok: false,
                            error: Some(reason),
                        }) if id == transfer_id && reason == crate::transfer::MISSING_OFFER => {
                            if self.transfers.is_offer_confirmed(transfer_id) {
                                continue;
                            }
                            let now_inst = tokio::time::Instant::now();
                            if now_inst < next_reoffer_at
                                || reoffer_attempts_since_wake >= 2
                                || total_unconfirmed_reoffers >= 6
                            {
                                continue;
                            }
                            let plan = {
                                let transfers = Arc::clone(&self.transfers);
                                tokio::task::spawn_blocking(move || {
                                    transfers.prepare_reoffer(transfer_id, peer_id)
                                })
                                .await
                                .unwrap_or(ReofferPlan::NotNeeded)
                            };
                            match plan {
                                ReofferPlan::NotNeeded => {}
                                ReofferPlan::Abort { status, reason } => {
                                    return Err(WorkerDecisionAbort::Terminal { status, reason });
                                }
                                ReofferPlan::Send { snapshot, note } => {
                                    let offer = WireMessage::FileTransferOffer {
                                        transfer_id,
                                        sender_device_id: self.device_id(),
                                        sender_device_name: self.local_profile().device_name,
                                        entries: snapshot.entries,
                                        total_bytes: snapshot.total_bytes,
                                        note,
                                        created_at_ms: snapshot.created_at_ms,
                                    };
                                    let outcome = tokio::select! {
                                        biased;
                                        decision = &mut resp_rx => {
                                            return decision.map_err(|_| WorkerDecisionAbort::Cancelled);
                                        }
                                        _ = crate::transfer::wait_cancelled(&cancel_flag, Some(&cancel_notify)) => {
                                            self.send_to_peer(
                                                peer_id,
                                                &WireMessage::FileTransferCancel {
                                                    transfer_id,
                                                    reason: Some("transfer cancelled".into()),
                                                },
                                            )
                                            .await;
                                            return Err(WorkerDecisionAbort::Cancelled);
                                        }
                                        res = self.send_offer_once(peer_id, &offer, transfer_id) => res,
                                    };
                                    if cancel_flag.load(Ordering::Acquire) {
                                        self.send_to_peer(
                                            peer_id,
                                            &WireMessage::FileTransferCancel {
                                                transfer_id,
                                                reason: Some("transfer cancelled".into()),
                                            },
                                        )
                                        .await;
                                        return Err(WorkerDecisionAbort::Cancelled);
                                    }
                                    match outcome {
                                        OfferSendOutcome::ConfirmedPending => {
                                            self.transfers.mark_offer_confirmed(transfer_id);
                                            transient_reoffer_failures = 0;
                                        }
                                        OfferSendOutcome::Decision(decision) => {
                                            self.transfers.mark_offer_confirmed(transfer_id);
                                            return Ok(decision);
                                        }
                                        OfferSendOutcome::Unconfirmed => {
                                            reoffer_attempts_since_wake += 1;
                                            total_unconfirmed_reoffers += 1;
                                            transient_reoffer_failures = 0;
                                            let backoff_secs =
                                                (4u64 << reoffer_attempts_since_wake.min(3))
                                                    .min(30);
                                            next_reoffer_at = tokio::time::Instant::now()
                                                + std::time::Duration::from_secs(backoff_secs);
                                        }
                                        OfferSendOutcome::PermanentError(reason) => {
                                            return Err(WorkerDecisionAbort::Terminal {
                                                status: TransferStatus::Failed,
                                                reason,
                                            });
                                        }
                                        OfferSendOutcome::TransientError => {
                                            transient_reoffer_failures =
                                                transient_reoffer_failures.saturating_add(1);
                                            let backoff_secs =
                                                (2u64 << transient_reoffer_failures.min(4)).min(30);
                                            next_reoffer_at = tokio::time::Instant::now()
                                                + std::time::Duration::from_secs(backoff_secs);
                                        }
                                    }
                                }
                            }
                        }
                        // A silent legacy peer may be waiting for a decision, or may
                        // have cleared a decline. Silence never authorizes a re-offer.
                        _ => {}
                    }
                }
            })
            .await;
            match wait_result {
                Ok(res) => res,
                Err(_) => Err(WorkerDecisionAbort::TimedOut),
            }
        };

        let decision = match decision {
            Ok(d) => d,
            Err(WorkerDecisionAbort::Cancelled) => {
                if let Some(snap) = self.transfers.update_state(transfer_id, |st| {
                    if !st.snapshot.is_terminal() {
                        st.snapshot.status = TransferStatus::Cancelled;
                        st.snapshot.error = Some("transfer cancelled".into());
                    }
                }) {
                    self.emit_transfer_updated(snap);
                }
                return;
            }
            Err(WorkerDecisionAbort::Terminal { status, reason }) => {
                if let Some(snap) = self.transfers.update_state(transfer_id, |st| {
                    if !st.snapshot.is_terminal() {
                        st.snapshot.status = status;
                        if status == TransferStatus::Failed {
                            st.withdrawal = Withdrawal::Pending;
                        }
                        st.sender_accepted = false;
                        st.restart_worker = false;
                        st.snapshot.error = Some(reason.clone());
                        st.snapshot.bytes_per_sec = 0;
                        st.snapshot.eta_secs = None;
                    }
                }) {
                    self.emit_transfer_updated(snap);
                }
                if status == TransferStatus::Failed {
                    self.deliver_withdrawal(peer_id, transfer_id, Some(reason)).await;
                }
                return;
            }
            Err(WorkerDecisionAbort::TimedOut) => {
                if let Some(snap) = self.transfers.update_state(transfer_id, |st| {
                    st.snapshot.status = TransferStatus::Failed;
                    st.sender_accepted = false;
                    st.restart_worker = false;
                    st.snapshot.error = Some("timed out waiting for recipient to accept".into());
                    st.withdrawal = Withdrawal::Pending;
                }) {
                    self.emit_transfer_updated(snap);
                }
                self.deliver_withdrawal(peer_id, transfer_id, Some("offer timed out".into())).await;
                return;
            }
        };

        if !decision.accepted {
            let status = if cancel_flag.load(Ordering::Relaxed) {
                TransferStatus::Cancelled
            } else {
                TransferStatus::Declined
            };
            if let Some(snap) = self.transfers.update_state(transfer_id, |st| {
                if !matches!(
                    st.snapshot.status,
                    TransferStatus::Completed | TransferStatus::Cancelled
                ) {
                    st.sender_accepted = false;
                    st.snapshot.status = status;
                    st.snapshot.error = decision.reason.clone();
                }
            }) {
                self.emit_transfer_updated(snap);
            }
            return;
        }

        if let Some(snap) = self.transfers.update_state(transfer_id, |st| {
            if st.cancel_flag.load(Ordering::Acquire) {
                return;
            }
            st.sender_accepted = true;
            if recovering {
                st.completed_file_bytes = 0;
                st.snapshot.completed_files = 0;
                st.snapshot.transferred_bytes = 0;
                st.snapshot.error = None;
            }
            st.snapshot.status = TransferStatus::Transferring;
        }) {
            self.emit_transfer_updated(snap);
        } else {
            return;
        }

        let resume_map: HashMap<u32, u64> = decision
            .resume_offsets
            .into_iter()
            .map(|r| (r.file_index, r.byte_offset))
            .collect();

        let mut last_file_snapshot = Instant::now();
        for entry in entries.iter().filter(|e| !e.is_dir) {
            if cancel_flag.load(Ordering::Relaxed) {
                return;
            }
            let local_path = {
                let mut found = None;
                let _ = self.transfers.progress_if(transfer_id, false, |st| {
                    found = st.local_sources.get(&entry.file_index).cloned();
                    st.snapshot.current_file = Some(entry.relative_path.clone());
                    st.active_file_bytes = 0;
                });
                match found {
                    Some(p) => p,
                    None => return,
                }
            };

            let mut start_offset = resume_map.get(&entry.file_index).copied().unwrap_or(0);
            let mut retry_budget = crate::transfer::FileRetryBudget::new(start_offset);
            loop {
                if cancel_flag.load(Ordering::Acquire) {
                    return;
                }
                let mut remote_rejected = false;
                let mut clip_unavailable = false;
                let attempt_peer_epoch = self.transfers.peer_ready_epoch(transfer_id);
                let need_checkpoint = retry_budget.needs_checkpoint_query(recovering, start_offset);
                retry_budget.start_attempt();
                let result: Result<(), String> = async {
                    let mut resume_ready = false;
                    if need_checkpoint {
                        let reply = tokio::select! {
                            biased;
                            _ = crate::transfer::wait_cancelled(&cancel_flag, Some(&cancel_notify)) => {
                                return Err("transfer cancelled".into());
                            }
                            reply = self.query_transfer(peer_id, transfer_id, Some(entry.file_index)) => reply?,
                        };
                        match reply {
                            WireMessage::FileTransferCheckpoint {
                                transfer_id: id,
                                file_index,
                                offset,
                                completed,
                                resume_ready: peer_resume_ready,
                            } if id == transfer_id
                                && file_index == entry.file_index
                                && offset <= entry.size_bytes =>
                            {
                                if completed {
                                    return Ok(());
                                }
                                retry_budget.observe_confirmed_checkpoint(offset);
                                start_offset = offset;
                                resume_ready = peer_resume_ready;
                            }
                            WireMessage::FileTransferResponse {
                                transfer_id: id,
                                accepted: false,
                                reason,
                                ..
                            } if id == transfer_id => {
                                remote_rejected = true;
                                return Err(reason.unwrap_or_else(|| {
                                    "transfer cancelled by recipient".into()
                                }));
                            }
                            _ => return Err("receiver has no checkpoint".into()),
                        }
                    }
                    let link = self.transfer_link(peer_id).await?;
                    let (mut send, mut recv) = self
                        .open_bi_on_link(&link)
                        .await
                        .map_err(|e| e.to_string())?;
                    let mut last_emit = Instant::now();
                    let _ = self.transfers.progress_if(transfer_id, false, |st| {
                        st.active_file_bytes = start_offset;
                    });
                    let file = tokio::fs::File::open(&local_path)
                        .await
                        .map_err(|e| e.to_string())?;
                    self.transfers.authorize_source(
                        transfer_id,
                        entry.file_index,
                        &file.metadata().await.map_err(|e| e.to_string())?,
                    )?;
                    if let Err(error) = self.check_outgoing_sources(transfer_id, &link) {
                        clip_unavailable = true;
                        return Err(error);
                    }
                    stream_open_file(
                        &mut send,
                        &mut recv,
                        file,
                        StreamOpenParams {
                            transfer_id,
                            file_index: entry.file_index,
                            local_path: &local_path,
                            start_offset,
                            resume_ready,
                            cancel_flag: &cancel_flag,
                            cancel_notify: Some(&cancel_notify),
                        },
                        |file_bytes_sent| {
                            let should_emit =
                                last_emit.elapsed() >= std::time::Duration::from_millis(120);
                            if !should_emit && file_bytes_sent < entry.size_bytes {
                                return;
                            }
                            if let Some(snap) =
                                self.transfers.progress_if(transfer_id, should_emit, |st| {
                                    st.record_file_progress(file_bytes_sent);
                                })
                            {
                                last_emit = Instant::now();
                                self.emit_transfer_updated(snap);
                            }
                        },
                    )
                    .await
                }
                .await;
                let Err(error) = result else { break };
                if cancel_flag.load(Ordering::Acquire) {
                    return;
                }
                let resume = if clip_unavailable {
                    // A deleted or moved clip no longer authorizes this offer.
                    let reason = "The original clip is no longer available.".to_string();
                    if self.cancel_transfer(transfer_id, Some(reason)).await.is_ok() {
                        return;
                    }
                    None
                } else if remote_rejected {
                    None
                } else if let Some(delay) = retry_budget.record_failure() {
                    let deadline = tokio::time::Instant::now() + delay;
                    loop {
                        tokio::select! {
                            biased;
                            _ = crate::transfer::wait_cancelled(&cancel_flag, Some(&cancel_notify)) => return,
                            _ = tokio::time::sleep_until(deadline) => break,
                            _ = peer_wake.notified() => {
                                if self.transfers.peer_ready_epoch(transfer_id) > attempt_peer_epoch {
                                    break;
                                }
                            }
                        }
                    }
                    continue;
                } else {
                    Some((attempt_peer_epoch, &mut retry_budget))
                };
                match self.transfers.finalize_outgoing_failure_or_rearm(transfer_id, &error, resume) {
                    crate::transfer::OutgoingFailureOutcome::RetryNow => continue,
                    crate::transfer::OutgoingFailureOutcome::Updated(snap) => self.emit_transfer_updated(*snap),
                    crate::transfer::OutgoingFailureOutcome::Done => {}
                }
                return;
            }

            let should_emit = last_file_snapshot.elapsed() >= std::time::Duration::from_millis(120);
            // The receiver journals each install. After restart the sender queries its
            // checkpoints, so per-file sender progress does not need another disk write.
            if let Some(snap) = self.transfers.progress_if(transfer_id, should_emit, |st| {
                st.completed_file_bytes =
                    st.completed_file_bytes.saturating_add(entry.size_bytes);
                st.active_file_bytes = 0;
                st.snapshot.completed_files = st.snapshot.completed_files.saturating_add(1);
                st.snapshot.transferred_bytes =
                    st.completed_file_bytes.min(st.snapshot.total_bytes);
            }) {
                last_file_snapshot = Instant::now();
                self.emit_transfer_updated(snap);
            }
        }

        if let Some(snap) = self.transfers.update_state(transfer_id, |st| {
            if !st.snapshot.is_terminal() {
                st.snapshot.status = TransferStatus::Completed;
                st.snapshot.transferred_bytes = st.snapshot.total_bytes;
                st.snapshot.current_file = None;
                st.snapshot.bytes_per_sec = 0;
                st.snapshot.eta_secs = Some(0);
            }
        }) {
            self.emit_transfer_updated(snap);
        }
    }

    /// Accepts an incoming direct file transfer offer and saves received files into `save_dir`
    /// (or the configured default download directory if `None`).
    pub async fn accept_transfer(
        self: &Arc<Self>,
        transfer_id: Uuid,
        save_dir_override: Option<PathBuf>,
    ) -> Result<TransferSnapshot, EngineError> {
        let current = self
            .transfers
            .get_snapshot(transfer_id)
            .ok_or_else(|| EngineError::State("transfer not found".into()))?;
        let lock = self
            .transfers
            .receive_lock(transfer_id, current.peer_device_id)
            .ok_or_else(|| EngineError::State("not an incoming offer".into()))?;
        let _guard = lock.lock().await;
        let save_dir = save_dir_override.unwrap_or_else(|| self.transfers.default_download_dir());
        let (peer_id, updated) = {
            let transfers = Arc::clone(&self.transfers);
            tokio::task::spawn_blocking(move || -> Result<(DeviceId, TransferSnapshot), EngineError> {
                std::fs::create_dir_all(&save_dir)?;
                let save_dir = std::fs::canonicalize(save_dir)?;

                let peer_id = {
                    let snap = transfers
                        .get_snapshot(transfer_id)
                        .ok_or_else(|| EngineError::State("transfer not found".into()))?;
                    if snap.direction != TransferDirection::Incoming {
                        return Err(EngineError::State(
                            "cannot accept an outgoing transfer".into(),
                        ));
                    }
                    if snap.status != TransferStatus::Offered {
                        return Err(EngineError::State("offer already decided".into()));
                    }
                    snap.peer_device_id
                };

                let decided = transfers
                    .decide_incoming(transfer_id, Some(save_dir), None)
                    .map_err(EngineError::State)?;
                Ok((peer_id, decided))
            })
            .await
            .map_err(|e| EngineError::State(e.to_string()))??
        };
        let updated = self.resolve_transfer_snapshot(updated);
        self.emit_transfer_updated(updated.clone());

        self.send_to_peer(
            peer_id,
            &WireMessage::FileTransferResponse {
                transfer_id,
                accepted: true,
                reason: None,
                resume_offsets: Vec::new(),
            },
        )
        .await;

        Ok(updated)
    }

    /// Declines an incoming direct file transfer offer and notifies the sender immediately.
    pub async fn decline_transfer(
        self: &Arc<Self>,
        transfer_id: Uuid,
        reason: Option<String>,
    ) -> Result<(), EngineError> {
        let current = self
            .transfers
            .get_snapshot(transfer_id)
            .ok_or_else(|| EngineError::State("transfer not found".into()))?;
        let lock = self
            .transfers
            .receive_lock(transfer_id, current.peer_device_id)
            .ok_or_else(|| EngineError::State("not an incoming offer".into()))?;
        let _guard = lock.lock().await;
        let snap = self
            .transfers
            .decide_incoming(transfer_id, None, reason.clone())
            .map_err(EngineError::State)?;
        self.emit_transfer_updated(snap.clone());
        self.send_to_peer(
            snap.peer_device_id,
            &WireMessage::FileTransferResponse {
                transfer_id,
                accepted: false,
                reason,
                resume_offsets: Vec::new(),
            },
        )
        .await;
        Ok(())
    }

    /// Cancels an active or pending file transfer immediately on both sender and receiver.
    pub async fn cancel_transfer(
        self: &Arc<Self>,
        transfer_id: Uuid,
        reason: Option<String>,
    ) -> Result<(), EngineError> {
        let (peer_id, snap) = self
            .transfers
            .mark_cancelled(transfer_id, reason.clone(), true)
            .ok_or_else(|| EngineError::State("transfer not found".into()))?;
        self.emit_transfer_updated(snap);
        self.deliver_withdrawal(peer_id, transfer_id, reason).await;
        Ok(())
    }

    async fn deliver_withdrawal(&self, peer: DeviceId, id: Uuid, reason: Option<String>) {
        let Some(link) = self.peer_links.read().await.get(&peer).cloned() else { return };
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let (mut send, mut recv) = self.open_bi_on_link(&link).await.ok()?;
            if !self.transfers.withdrawal_pending(peer, id) {
                return None;
            }
            send.set_priority(crate::transfer::STREAM_PRIORITY_URGENT);
            send.write_wire(&WireMessage::FileTransferCancel { transfer_id: id, reason }).await.ok()?;
            send.finish().await;
            if matches!(recv.read_wire().await,
                Ok(Some(WireMessage::FileTransferAck { transfer_id, file_index: None, ok: true, .. }))
                    if transfer_id == id
            ) {
                self.transfers.confirm_withdrawal(id);
            }
            Some(())
        }).await;
    }

    async fn handle_incoming_file_stream(self: &Arc<Self>, stream: IncomingFileStream) {
        let IncomingFileStream {
            peer_id: from_peer,
            transfer_id,
            file_index,
            start_offset,
            expected_remaining_bytes,
            wait_for_resume_ready,
            mut send,
            mut recv,
        } = stream;

        let Some(lock) = self.transfers.receive_lock(transfer_id, from_peer) else {
            nack_file(&mut send, transfer_id, file_index, "unknown transfer_id".into()).await;
            return;
        };
        let _guard = lock.lock().await;
        let reconcile_res = {
            let transfers = Arc::clone(&self.transfers);
            tokio::task::spawn_blocking(move || transfers.reconcile_install(transfer_id))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r)
        };
        if let Err(err) = reconcile_res {
            nack_file(&mut send, transfer_id, file_index, err).await;
            return;
        }
        let Some(snap) = self.transfers.get_snapshot(transfer_id) else {
            nack_file(&mut send, transfer_id, file_index, "unknown transfer_id".into()).await;
            return;
        };

        if snap.peer_device_id != from_peer || snap.direction != TransferDirection::Incoming {
            nack_file(
                &mut send,
                transfer_id,
                file_index,
                "unauthorized peer for transfer".into(),
            )
            .await;
            return;
        }

        let Some(entry) = snap.entries.iter().find(|e| e.file_index == file_index).cloned() else {
            nack_file(&mut send, transfer_id, file_index, "unknown file_index".into()).await;
            return;
        };

        if self.transfers.file_finished(transfer_id, file_index) {
            ack_file(&mut send, transfer_id, file_index).await;
            return;
        }

        if snap.save_dir.is_none()
            || !matches!(
                snap.status,
                TransferStatus::Transferring | TransferStatus::Failed
            )
            || entry.is_dir
            || start_offset.checked_add(expected_remaining_bytes) != Some(entry.size_bytes)
        {
            nack_file(
                &mut send,
                transfer_id,
                file_index,
                "transfer stream rejected by receiver state".into(),
            )
            .await;
            return;
        }
        let Some(part_path) = self.transfers.partial_path(transfer_id, file_index) else {
            nack_file(
                &mut send,
                transfer_id,
                file_index,
                "missing partial transfer path".into(),
            )
            .await;
            return;
        };
        if let Some(root) = snap.save_dir.filter(|_| expected_remaining_bytes != 0) {
            let space = tokio::task::spawn_blocking(move || {
                crate::transfer::check_transfer_space(&root, expected_remaining_bytes)
            }).await.map_err(|_| "could not check the download folder's free space".to_owned()).and_then(|result| result);
            if let Err(reason) = space {
                if let Some(updated) = self.transfers.update_state(transfer_id, |state| {
                    state.snapshot.status = TransferStatus::Failed;
                    state.snapshot.error = Some(reason.clone());
                    state.snapshot.bytes_per_sec = 0;
                    state.snapshot.eta_secs = None;
                }) {
                    self.emit_transfer_updated(updated);
                }
                nack_file(&mut send, transfer_id, file_index, reason).await;
                return;
            }
        }
        let cancel_flag = self
            .transfers
            .cancel_flag(transfer_id)
            .unwrap_or_else(|| Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let cancel_notify = self.transfers.cancel_notify(transfer_id);

        let _ = self.transfers.update_state(transfer_id, |st| {
            st.snapshot.status = TransferStatus::Transferring;
            st.snapshot.current_file = Some(entry.relative_path.clone());
            st.snapshot.error = None;
            st.active_file_bytes = start_offset;
        });

        let mut last_emit = Instant::now();
        let recv_res = receive_file_part(
            &mut send,
            &mut recv,
            ReceivePartParams {
                transfer_id,
                file_index,
                relative_path: &entry.relative_path,
                part_path: &part_path,
                start_offset,
                expected_remaining_bytes,
                unix_mode: entry.unix_mode,
                cancel_flag: &cancel_flag,
                cancel_notify: cancel_notify.as_deref(),
                wait_for_resume_ready,
            },
            |file_bytes_recv| {
                let should_emit = last_emit.elapsed() >= std::time::Duration::from_millis(120);
                if !should_emit
                    && file_bytes_recv < start_offset.saturating_add(expected_remaining_bytes)
                {
                    return;
                }
                if let Some(updated) = self.transfers.progress_if(transfer_id, should_emit, |st| {
                    st.record_file_progress(file_bytes_recv);
                }) {
                    last_emit = Instant::now();
                    self.emit_transfer_updated(updated);
                }
            },
        )
        .await;

        let outcome = match recv_res {
            Ok(digest) => {
                let transfers = Arc::clone(&self.transfers);
                let part_owned = part_path.clone();
                let installed = tokio::task::spawn_blocking(move || {
                    transfers.install_file(transfer_id, file_index, &part_owned, digest)
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
                match installed {
                    Ok(updated) => Ok(updated),
                    Err(err) => {
                        // `receive_file_part` succeeded, so the sender is awaiting our ACK/NACK!
                        nack_file(&mut send, transfer_id, file_index, err.clone()).await;
                        Err(err)
                    }
                }
            }
            Err(err) => Err(err),
        };

        match outcome {
            Ok(updated) => {
                if let Some(updated) = updated {
                    self.emit_transfer_updated(updated);
                }
                ack_file(&mut send, transfer_id, file_index).await;
            }
            Err(err) => {
                let is_cancel = cancel_flag.load(Ordering::Acquire);
                if is_cancel
                    && self
                        .transfers
                        .get_snapshot(transfer_id)
                        .is_some_and(|s| s.status == TransferStatus::Cancelled)
                {
                    let _ = tokio::fs::remove_file(&part_path).await;
                }
                if let Some(updated) = self.transfers.update_state(transfer_id, |st| {
                    if !st.snapshot.is_terminal() {
                        st.snapshot.status = if is_cancel {
                            TransferStatus::Cancelled
                        } else {
                            TransferStatus::Failed
                        };
                        st.snapshot.error = Some(err.clone());
                        st.snapshot.bytes_per_sec = 0;
                        st.snapshot.eta_secs = None;
                    }
                }) {
                    self.emit_transfer_updated(updated);
                }
            }
        }
    }


    async fn open_bi_on_link(
        &self,
        link: &ActivePeerLink,
    ) -> Result<(PeerSendStream, PeerRecvStream), NetworkError> {
        const OPEN_BI_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
        if let Some(conn) = &link.quic {
            let (s, r) = tokio::time::timeout(OPEN_BI_TIMEOUT, conn.open_bi())
                .await
                .map_err(|_| NetworkError::Quic("open_bi timed out".into()))?
                .map_err(|e| NetworkError::Quic(e.to_string()))?;
            return Ok((PeerSendStream::Quic(s), PeerRecvStream::Quic(r)));
        }
        #[cfg(feature = "iroh-transport")]
        if let Some(conn) = &link.iroh {
            let (s, r) = tokio::time::timeout(OPEN_BI_TIMEOUT, conn.open_bi())
                .await
                .map_err(|_| NetworkError::Quic("iroh open_bi timed out".into()))?
                .map_err(|e| NetworkError::Quic(e.to_string()))?;
            return Ok((PeerSendStream::Iroh(s), PeerRecvStream::Iroh(r)));
        }
        Err(NetworkError::Quic("no active transport on link".into()))
    }

    async fn pull_blob_from_link(
        &self,
        link: &ActivePeerLink,
        item_id: Uuid,
        blob_hash: [u8; 32],
        expected_size: u64,
    ) -> Result<Vec<u8>, EngineError> {
        let mut assembler = ChunkAssembler::new(blob_hash, expected_size);
        let mut offset = 0u64;

        loop {
            let (data, eof) = self
                .read_blob_chunk(link, item_id, blob_hash, offset, expected_size)
                .await?;
            assembler.push_chunk(offset, &data)?;
            offset += data.len() as u64;
            if eof {
                break;
            }
        }
        let bytes = tokio::task::spawn_blocking(move || assembler.finalize_and_verify())
            .await
            .map_err(|e| EngineError::State(e.to_string()))??;
        Ok(bytes)
    }

    async fn read_blob_chunk(
        &self,
        link: &ActivePeerLink,
        item_id: Uuid,
        blob_hash: [u8; 32],
        offset: u64,
        size: u64,
    ) -> Result<(Vec<u8>, bool), EngineError> {
        tokio::time::timeout(std::time::Duration::from_secs(60), async {
            let (mut send, mut recv) = self.open_bi_on_link(link).await?;
            send.set_priority(crate::transfer::STREAM_PRIORITY_BLOB);
            send.write_wire(&WireMessage::PullBlobRequest {
                item_id,
                blob_hash,
                relative_path: None,
                offset,
                length: FILE_CHUNK_SIZE as u32,
            })
            .await?;
            send.finish().await;
            match recv.read_wire().await? {
                Some(WireMessage::PullBlobChunk {
                    item_id: id,
                    blob_hash: hash,
                    offset: pos,
                    data,
                    eof,
                    total_size,
                }) if id == item_id
                    && hash == blob_hash
                    && pos == offset
                    && total_size == size
                    && data.len() as u64 == size.saturating_sub(offset).min(FILE_CHUNK_SIZE as u64)
                    && (eof || !data.is_empty())
                    && offset
                        .checked_add(data.len() as u64)
                        .is_some_and(|end| end <= size && eof == (end == size)) =>
                {
                    Ok((data, eof))
                }
                _ => Err(BlobError::NotFound(hex::encode(blob_hash)).into()),
            }
        })
        .await
        .map_err(|_| EngineError::State("blob chunk timed out".into()))?
    }

    // -------------------------------------------------------------------------
    // Search, GC, Encrypted Export/Import Backups
    // -------------------------------------------------------------------------

    pub fn search(&self, filter: &SearchFilter) -> Result<Vec<PasteRecord>, EngineError> {
        Ok(self.storage.search_items(filter)?)
    }

    pub fn run_gc(&self) -> Result<usize, EngineError> {
        let (ttl, max_bytes) = self.gc_policy();
        self.run_gc_with_policy(ttl, max_bytes)
    }

    /// Runs the clean-up a user asked for. Saving a clip or another clean-up can be in the way, so
    /// this tries for up to `patience` and returns `None` when nothing was cleaned. It never queues
    /// for the lock: a download can hold it for long, and copying would have to wait as well.
    /// Blocks the calling thread.
    pub fn run_gc_within(
        &self,
        patience: std::time::Duration,
    ) -> Result<Option<usize>, EngineError> {
        let (ttl, max_bytes) = self.gc_policy();
        let deadline = Instant::now() + patience;
        loop {
            let cleaned = self.try_gc_with_policy(ttl, max_bytes)?;
            if cleaned.is_some() || Instant::now() >= deadline {
                return Ok(cleaned);
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    fn gc_policy(&self) -> (u64, u64) {
        let cfg = self.config.read().expect("cfg lock");
        (cfg.media_ttl_ms, cfg.max_storage_bytes)
    }

    fn run_gc_with_policy(&self, ttl: u64, max_bytes: u64) -> Result<usize, EngineError> {
        Ok(self.try_gc_with_policy(ttl, max_bytes)?.unwrap_or(0))
    }

    /// Returns `None` when stored files are in use, so nothing was cleaned.
    fn try_gc_with_policy(&self, ttl: u64, max_bytes: u64) -> Result<Option<usize>, EngineError> {
        let now = now_unix_ms();
        self.expire_otp_badges(now)?;
        let Ok(_guard) = self.blob_lifecycle.try_write() else { return Ok(None); };
        let gc = self.storage.run_gc_with_expirations(now, ttl, max_bytes, Some(self.device_id()))?;
        self.notify_expired_items(&gc.expired);
        if let Ok((circle, epoch)) = self.circle_id_and_epoch() {
            let peers: Vec<_> = self.active_members().into_iter().map(|member| member.device_id)
                .filter(|id| *id != self.device_id()).collect();
            self.storage.compact_acknowledged_tombstones(circle, epoch, &peers)?;
        }
        let mut candidates = gc.orphaned;
        candidates.extend(self.blob_store.stale_blob_candidates()?);
        let count = self.delete_unreferenced_blobs(candidates)?;
        if let Ok(resumes) = self.attachment_resumes.try_lock() {
            let (dir, limit) = {
                let config = self.config.read().expect("cfg lock");
                (config.data_dir.join("clipboard-partials"), config.max_storage_bytes)
            };
            if dir.exists() {
                prepare_clipboard_partial(&dir, "", 0, limit, &resumes)?;
            }
        }
        self.clean_clipboard_cache()?;
        Ok(Some(count))
    }

    fn delete_unreferenced_blobs(&self, hashes: Vec<[u8; 32]>) -> Result<usize, EngineError> {
        let mut count = 0;
        for hash in hashes.into_iter().collect::<HashSet<_>>() {
            if let Some(result) = self.storage.with_unreferenced_blob(&hash, Some(self.device_id()), || self.blob_store.delete_blob(&hash))? {
                result?;
                count += 1;
            }
        }
        Ok(count)
    }

    // -------------------------------------------------------------------------
    // Direct Peer Connection & Stream Handlers
    // -------------------------------------------------------------------------

    /// Explicitly connects to a trusted circle peer over direct QUIC TLS 1.3 mTLS (LAN or Tailscale)
    /// and starts acknowledged clipboard catch-up.
    pub async fn connect_peer_quic(
        self: &Arc<Self>,
        peer_id: DeviceId,
        addr: SocketAddr,
    ) -> Result<(), EngineError> {
        self.connect_peer_quic_inner(peer_id, addr, false).await
    }

    async fn connect_peer_quic_inner(
        self: &Arc<Self>,
        peer_id: DeviceId,
        addr: SocketAddr,
        preferred_reconnect: bool,
    ) -> Result<(), EngineError> {
        let peer = self.member_profile(peer_id)?;
        let primary = self.quic.connect_trusted_peer(addr, peer.ed25519_pub);
        // Only race a stalled handshake for the preferred route of an active
        // send. Both dials use the same peer pin and shared six-second deadline.
        // Only the winner can start an application session or resume an offer.
        let conn = if preferred_reconnect && self.transfers.has_pending_send_to(peer_id) {
            let fallback = async {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                self.quic.reconnect_from_fresh_port(addr, peer.ed25519_pub).await
            };
            tokio::select! {
                biased;
                result = primary => result?,
                Ok(conn) = fallback => conn,
            }
        } else {
            primary.await?
        };
        let link = ActivePeerLink {
            device_id: peer_id,
            initiator: self.device_id(),
            session: Uuid::new_v4(),
            tier: connectivity::route_tier(addr.ip()),
            remote_boot_id: None,
            supports_spaces: false,
            supports_delete_notices: false,
            remote_control: None,
            established_at: Instant::now(),
            quic: Some(conn),
            #[cfg(feature = "iroh-transport")]
            iroh: None,
        };
        self.establish_session(link, Some(addr)).await
    }

    async fn handle_incoming_quic_connection(self: &Arc<Self>, conn: quinn::Connection) {
        let alpn = QuicTransport::negotiated_alpn(&conn);

        // Personal sync (`/unisync/sync/1`) enforces strict Personal Circle membership, while still
        // letting a recently-revoked Personal member receive its signed revocation notice via
        // `accept_authenticated_peer`. Any Team-only peer or stranger is closed immediately with 4001.
        if alpn.as_deref() == Some(UNISYNC_ALPN) {
            let Some((peer_pub, peer_id)) = QuicTransport::peer_identity_from_connection(&conn)
            else {
                conn.close(3u32.into(), b"missing peer cert");
                return;
            };
            let personal_known = {
                let guard = self.circle.read().expect("circle lock");
                guard.as_ref().is_some_and(|c| {
                    c.find_member_by_ed25519(&peer_pub).is_some()
                        || c.revocation_for(peer_id)
                            .is_some_and(|(m, _)| m.ed25519_pub == peer_pub)
                })
            };
            if !personal_known {
                conn.close(
                    QUIC_ERR_UNTRUSTED_PERSONAL_PEER.into(),
                    b"untrusted personal peer",
                );
                return;
            }
            let link = ActivePeerLink {
                device_id: peer_id,
                initiator: peer_id,
                session: Uuid::nil(),
                tier: connectivity::route_tier(conn.remote_address().ip()),
                remote_boot_id: None,
                supports_spaces: false,
                supports_delete_notices: false,
                remote_control: None,
                established_at: Instant::now(),
                quic: Some(conn),
                #[cfg(feature = "iroh-transport")]
                iroh: None,
            };
            if let Err(error) = self.accept_authenticated_peer(link, peer_pub).await {
                self.record_connect_error(peer_id, &error);
            }
            return;
        }

        // All other ALPNs (Personal Pairing, Team Dispatch, Team Join, Team Nearby Join) pass
        // through the central Personal/Team firewall (`QuicTransport::classify_and_authorize_incoming`).
        match self.quic.classify_and_authorize_incoming(conn) {
            Ok(IncomingConnection::PersonalPair { conn, peer_id, .. }) => {
                self.handle_incoming_pairing_quic(conn, peer_id).await;
            }
            Ok(IncomingConnection::PersonalNearbyPair { conn, .. }) => {
                self.serve_nearby_pairing(conn).await;
            }
            Ok(IncomingConnection::TeamDispatch {
                conn,
                peer_ed25519,
                peer_id,
                authorized_circles,
            }) => {
                self.handle_incoming_team_dispatch_conn(
                    conn,
                    peer_ed25519,
                    peer_id,
                    authorized_circles,
                )
                .await;
            }
            Ok(IncomingConnection::TeamJoin {
                conn,
                peer_ed25519,
                peer_id,
            }) => {
                self.handle_incoming_team_join_quic(conn, peer_ed25519, peer_id)
                    .await;
            }
            Ok(IncomingConnection::TeamNearbyJoin {
                conn,
                peer_ed25519,
                peer_id,
            }) => {
                self.handle_incoming_team_nearby_join_quic(conn, peer_ed25519, peer_id)
                    .await;
            }
            Ok(IncomingConnection::PersonalSync { .. }) => {}
            Err(error) => {
                debug!("incoming QUIC connection blocked by Personal/Team firewall: {error}");
            }
        }
    }

    async fn handle_incoming_pairing_quic(
        self: &Arc<Self>,
        conn: quinn::Connection,
        peer_id: DeviceId,
    ) {
        let source = PairingSource::address(conn.remote_address().ip());
        let Some(_slot) = self.nearby_pairing.admit(source) else {
            return;
        };
        let Ok(Ok((send, recv))) =
            tokio::time::timeout(PAIRING_EXCHANGE_TIMEOUT, conn.accept_bi()).await
        else {
            return;
        };
        let closed = async {
            conn.closed().await;
        };
        let (send, recv) = (PeerSendStream::Quic(send), PeerRecvStream::Quic(recv));
        self.serve_pairing_stream(peer_id, send, recv, closed).await;
    }

    /// Acceptor side of SPAKE2 pairing, identical for direct QUIC and iroh.
    ///
    /// Replay safety: a byte-identical Intent for a known `session_id` is answered from the
    /// session cache (even after the PIN/QR was consumed or cleared) without touching the guard;
    /// a byte-identical Proof after commit re-sends the cached Commit without signing another
    /// epoch. Any other session needs the armed credential and consumes its single attempt.
    /// Consent: once the secret is proved, the joining device is shown to this device's user and
    /// nothing is signed until they approve (see [`Self::offer_pairing`]).
    /// Atomicity: the new epoch is durably persisted BEFORE the Commit is sent.
    /// `peer_id` is the identity that the connection itself has authenticated.
    async fn serve_pairing_stream(
        self: &Arc<Self>,
        peer_id: DeviceId,
        mut send: PeerSendStream,
        mut recv: PeerRecvStream,
        closed: impl Future<Output = ()> + Send,
    ) {
        let handshake = self.receive_pairing_proof(peer_id, &mut send, &mut recv);
        let Ok(Some(proof)) = tokio::time::timeout(PAIRING_EXCHANGE_TIMEOUT, handshake).await else {
            return;
        };
        let session_id = proof.session_id;
        let approval = match self.check_pairing_proof(&proof) {
            Ok(approval) => approval,
            Err(error) => {
                debug!("pairing proof refused: {error}");
                send_pairing_cancel(&mut send, session_id, public_pairing_reason(&error)).await;
                return;
            }
        };
        if let Some(join) = &approval {
            let decision = tokio::select! {
                decision = self.wait_for_approval(join) => decision,
                // The joining device may come back on another route with the same session.
                () = closed => return,
            };
            if let Some(reason) = decision.refusal() {
                send_pairing_cancel(&mut send, session_id, reason.into()).await;
                return;
            }
        }
        self.commit_pairing(&mut send, &proof, approval.as_ref())
            .await;
    }

    /// Verifies the proof. Returns what this device's user is asked, unless nobody has to be.
    /// The connection is registered under the sessions lock, which adding the device also takes.
    fn check_pairing_proof(
        self: &Arc<Self>,
        proof: &PairingProof,
    ) -> Result<Option<JoinApproval>, PairingError> {
        let hold_ms = nearby_pairing::APPROVAL_WINDOW.as_millis() as u64 + 30_000;
        let mut table = self.pairing_sessions.lock().expect("pairing sessions lock");
        let mut guard = self.pairing_guard.lock().expect("guard lock");
        let checked = table.check_proof(now_unix_ms(), hold_ms, proof, &mut guard);
        self.save_pairing_failures(&guard);
        Ok(match checked? {
            ProofCheck::Verified { profile, mode } if !self.is_pre_approved(&proof.session_id) => {
                Some(self.register_join(proof.session_id, mode, &profile))
            }
            _ => None,
        })
    }

    fn is_pre_approved(&self, session_id: &[u8; 16]) -> bool {
        self.pre_approved_sessions
            .lock()
            .expect("pre-approved sessions")
            .contains_key(session_id)
    }

    /// Answers the Intent and returns the Proof. A refusal has already been sent on `None`.
    async fn receive_pairing_proof(
        self: &Arc<Self>,
        peer_id: DeviceId,
        send: &mut PeerSendStream,
        recv: &mut PeerRecvStream,
    ) -> Option<PairingProof> {
        let Ok(Some(WireMessage::Pairing(PairingMessage::Intent(intent)))) =
            recv.read_wire_within(MAX_UNPAIRED_FRAME_SIZE).await
        else {
            return None;
        };
        let session_id = intent.session_id;

        let offer = match self.answer_pairing_intent(peer_id, &intent) {
            Ok(offer) => offer,
            Err(reason) => {
                send_pairing_cancel(send, session_id, reason).await;
                return None;
            }
        };
        send.write_wire(&WireMessage::Pairing(PairingMessage::Offer(offer)))
            .await
            .ok()?;
        match recv.read_wire_within(MAX_UNPAIRED_FRAME_SIZE).await {
            Ok(Some(WireMessage::Pairing(PairingMessage::Proof(proof))))
                if proof.session_id == session_id =>
            {
                Some(proof)
            }
            _ => None,
        }
    }

    fn answer_pairing_intent(
        &self,
        peer_id: DeviceId,
        intent: &PairingIntent,
    ) -> Result<PairingOffer, String> {
        if self.circle_key_freshness() == Some(KeyStatus::Stale) {
            return Err(STALE_CIRCLE_KEY.into());
        }
        let now = now_unix_ms();
        let mut table = self.pairing_sessions.lock().expect("pairing sessions lock");
        let pending = self
            .pending_pairing
            .lock()
            .expect("pairing lock")
            .as_ref()
            .map(|p| (p.mode, p.secret_bytes.clone(), p.expires_at_ms, p.ask_first));
        let mut guard = self.pairing_guard.lock().expect("guard lock");
        table.prune_with_guard(now, &mut guard);
        if let Some(replayed) = table.lookup_intent(now, intent) {
            return replayed.map_err(|e| public_pairing_reason(&e));
        }
        // A device that was told to join again may use its code once more, until a new one is
        // shown. That takes nothing from the single attempt of the displayed code, but a failure
        // counts like any other. The connection must belong to the device named in the request.
        let circle = membership_tag(self.circle.read().expect("circle lock").as_ref());
        let mut own_attempt = PairingGuard::with_failures(guard.failures());
        let earlier = (peer_id == intent.initiator_device_id)
            .then(|| {
                self.nearby_pairing
                    .take_join_code(intent.session_id, peer_id, intent.mode, &circle)
            })
            .flatten()
            .map(|secret| (intent.mode, secret, now.saturating_add(60_000), true));
        let attempt = if earlier.is_some() {
            &mut own_attempt
        } else {
            &mut *guard
        };
        let Some((mode, secret, expires_at_ms, ask_first)) = earlier.or(pending) else {
            return Err("Pairing is not open on the other device. Show a new code there.".into());
        };
        if now > expires_at_ms {
            return Err("The pairing code expired. Show a new code on the other device.".into());
        }
        let offer = table.handle_intent(
            now,
            &self.identity,
            self.local_profile(),
            mode,
            &secret,
            expires_at_ms,
            attempt,
            intent,
        );
        for _ in guard.failures()..own_attempt.failures() {
            guard.record_failure();
        }
        self.save_pairing_failures(&guard);
        let offer = offer.map_err(|e| {
            debug!("pairing intent refused: {e}");
            public_pairing_reason(&e)
        })?;
        if let Some(shown) = self
            .pending_pairing
            .lock()
            .expect("pairing lock")
            .as_mut()
            .filter(|shown| shown.mode == mode && shown.secret_bytes == secret)
        {
            shown.sessions.push(intent.session_id);
        }
        if ask_first {
            self.nearby_pairing
                .remember_join_code(intent.session_id, mode, secret);
        } else {
            let mut approved = self
                .pre_approved_sessions
                .lock()
                .expect("pre-approved sessions");
            approved.retain(|_, since| since.elapsed() < std::time::Duration::from_secs(3600));
            approved.insert(intent.session_id, Instant::now());
        }
        Ok(offer)
    }

    /// Signs the joining device into the circle (once per session) and sends it the result.
    /// `approval` is this device's user's answer, unless the code was shown for unattended use.
    async fn commit_pairing(
        self: &Arc<Self>,
        send: &mut PeerSendStream,
        proof: &PairingProof,
        approval: Option<&JoinApproval>,
    ) {
        let session_id = proof.session_id;
        let outcome = {
            let now = now_unix_ms();
            let mut table = self.pairing_sessions.lock().expect("pairing sessions lock");
            let mut pguard = self.pairing_guard.lock().expect("guard lock");
            let mut circle_guard = self.circle.write().expect("circle lock");
            let res = table.handle_proof_at(now, proof, &mut pguard, |identity, profile| {
                let current = circle_guard
                    .as_ref()
                    .ok_or_else(|| PairingError::Spake2("missing local circle".into()))?;
                if current.key_status() == KeyStatus::Stale {
                    return Err(PairingError::Rejected(STALE_CIRCLE_KEY.into()));
                }
                let decision = approval.map(|join| join.for_commit(&current.membership_tag()));
                if let Some(reason) = decision.and_then(|decision| decision.refusal()) {
                    return Err(PairingError::Rejected(reason.into()));
                }
                let mut next = current.clone();
                self.connectivity
                    .validate_profile(&self.storage, current, self.device_id(), profile)
                    .map_err(PairingError::Rejected)?;
                self.reconcile_team_identity(current)
                    .map_err(|e| PairingError::Serialization(e.to_string()))?;
                next.add_member(identity, profile.clone())?;
                self.storage
                    .save_circle_snapshot(next.snapshot())
                    .map_err(|e| {
                        PairingError::Serialization(format!(
                            "failed to persist circle before commit: {e}"
                        ))
                    })?;
                *circle_guard = Some(next.clone());
                self.nearby_pairing.use_joins(profile.device_id);
                Ok(next)
            });
            self.save_pairing_failures(&pguard);
            res.map(|o| {
                let info = circle_guard.as_ref().map(|c| {
                    (
                        c.snapshot().latest_epoch.clone(),
                        c.circle_id(),
                        c.current_epoch(),
                        c.active_members().len(),
                    )
                });
                (o, info)
            })
        };

        match outcome {
            Ok((o, info)) => {
                if o.newly_joined.is_some() {
                    // A code shown after this session started is for another device.
                    let mut shown = self.pending_pairing.lock().expect("pairing lock");
                    if shown
                        .as_ref()
                        .is_some_and(|shown| shown.sessions.contains(&session_id))
                    {
                        *shown = None;
                    }
                }
                let _ = send
                    .write_wire(&WireMessage::Pairing(PairingMessage::Commit(o.commit)))
                    .await;
                finish_and_drain(send, std::time::Duration::from_secs(3)).await;

                if let (Some(joined_profile), Some((new_epoch, circle_id, epoch_num, member_count))) =
                    (o.newly_joined, info)
                {
                    // Propagate the newly signed epoch to all OTHER already-connected circle devices!
                    self.broadcast_wire_message(&WireMessage::CircleUpdate(new_epoch), false)
                        .await;
                    let _ = self.events.send(EngineEvent::CircleUpdated {
                        circle_id,
                        epoch: epoch_num,
                        member_count,
                    });
                    let _ = self.events.send(EngineEvent::PairingCompleted {
                        peer: joined_profile,
                        circle_id,
                        epoch: epoch_num,
                    });
                }
            }
            Err(e) => {
                debug!("pairing commit failed: {e}");
                send_pairing_cancel(send, session_id, public_pairing_reason(&e)).await;
            }
        }
    }

    #[cfg(feature = "iroh-transport")]
    /// Connects to a trusted circle peer over Tier 3 `iroh` P2P QUIC and triggers bidirectional causal catch-up.
    pub async fn connect_peer_iroh(
        self: &Arc<Self>,
        peer_id: DeviceId,
        node_id: &str,
    ) -> Result<(), EngineError> {
        let iroh = self.iroh.read().expect("iroh lock").clone()
            .ok_or_else(|| EngineError::State("iroh P2P transport is unavailable".into()))?;
        let peer = self.member_profile(peer_id)?;
        let hint = self.saved_contact(peer_id).iroh;
        let conn = iroh.connect_trusted_with_hint(node_id, hint.as_deref()).await?;
        if *conn.remote_id().as_bytes() != peer.ed25519_pub {
            conn.close(4u32.into(), b"peer key mismatch");
            return Err(NetworkError::UntrustedPeer(peer_id).into());
        }
        let link = ActivePeerLink {
            device_id: peer_id,
            initiator: self.device_id(),
            session: Uuid::new_v4(),
            tier: TransportTier::P2pIroh,
            remote_boot_id: None,
            supports_spaces: false,
            supports_delete_notices: false,
            remote_control: None,
            established_at: Instant::now(),
            quic: None,
            iroh: Some(conn),
        };
        self.establish_session(link, None).await
    }

    #[cfg(feature = "iroh-transport")]
    async fn handle_incoming_iroh_connection(self: &Arc<Self>, conn: iroh::endpoint::Connection) {
        let alpn = conn.alpn();
        if alpn == UNISYNC_PAIR_ALPN {
            self.handle_incoming_pairing_iroh(conn).await;
            return;
        }
        if alpn != UNISYNC_ALPN {
            conn.close(2u32.into(), b"unknown alpn");
            return;
        }

        let remote_pub = *conn.remote_id().as_bytes();
        let peer_id = DeviceId::from_ed25519_pub(&remote_pub);


        let link = ActivePeerLink {
            device_id: peer_id,
            initiator: peer_id,
            session: Uuid::nil(),
            tier: TransportTier::P2pIroh,
            remote_boot_id: None,
            supports_spaces: false,
            supports_delete_notices: false,
            remote_control: None,
            established_at: Instant::now(),
            quic: None,
            iroh: Some(conn),
        };
        if let Err(error) = self.accept_authenticated_peer(link, remote_pub).await {
            self.record_connect_error(peer_id, &error);
        }
    }

    #[cfg(feature = "iroh-transport")]
    async fn handle_incoming_pairing_iroh(self: &Arc<Self>, conn: iroh::endpoint::Connection) {
        // An iroh node can be dialled from anywhere, so answer only while a code is in use.
        if !self.is_pairing_open() {
            conn.close(5u32.into(), b"pairing is not open on this device");
            return;
        }
        let source = PairingSource::Node(*conn.remote_id().as_bytes());
        let Some(_slot) = self.nearby_pairing.admit(source) else {
            return;
        };
        let Ok(Ok((send, recv))) =
            tokio::time::timeout(PAIRING_EXCHANGE_TIMEOUT, conn.accept_bi()).await
        else {
            return;
        };
        let closed = async {
            conn.closed().await;
        };
        let peer_id = DeviceId::from_ed25519_pub(conn.remote_id().as_bytes());
        let (send, recv) = (PeerSendStream::Iroh(send), PeerRecvStream::Iroh(recv));
        self.serve_pairing_stream(peer_id, send, recv, closed).await;
    }

    /// A code is on display, or a device that already used one may still need its reply.
    #[cfg(feature = "iroh-transport")]
    fn is_pairing_open(&self) -> bool {
        let now = now_unix_ms();
        let pending = self.pending_pairing.lock().expect("pairing lock");
        if pending.as_ref().is_some_and(|p| now <= p.expires_at_ms) {
            return true;
        }
        drop(pending);
        let mut table = self.pairing_sessions.lock().expect("pairing sessions lock");
        let mut guard = self.pairing_guard.lock().expect("guard lock");
        table.prune_with_guard(now, &mut guard);
        !table.is_empty()
    }

    async fn handle_trusted_message(
        self: &Arc<Self>,
        from_peer: DeviceId,
        msg: WireMessage,
    ) -> Option<WireMessage> {
        if let WireMessage::RemoteControlRequest(request) = msg {
            let engine = self.clone();
            let reply = tokio::task::spawn_blocking(move || {
                engine.handle_remote_control(from_peer, request)
            }).await.ok()?;
            return Some(WireMessage::RemoteControlResponse(Box::new(reply)));
        }
        if self.member_profile(from_peer).is_err() {
            return None;
        }
        match msg {
            WireMessage::Hello { .. } | WireMessage::Heartbeat { .. } => None,
            WireMessage::ReplicaHello => self.replica_peer(from_peer).map(|_| WireMessage::ReplicaHello),
            WireMessage::ReplicaRevisionHello => self.replica_peer(from_peer).map(|_| {
                self.revision_capable_peers.lock().expect("revision peers lock").insert(from_peer);
                WireMessage::ReplicaRevisionHello
            }),
            WireMessage::ClipboardDownloadPolicyExchange { circle_id, update } => {
                if self.circle_id_and_epoch().ok().map(|(circle, _)| circle) != Some(circle_id) {
                    return None;
                }
                if let Some(rule) = update {
                    if let Err(error) = self.accept_clipboard_rule(circle_id, rule) {
                        debug!("clipboard download rule rejected: {error}");
                    }
                }
                self.shared_clipboard_rule(circle_id).ok().map(|update| {
                    WireMessage::ClipboardDownloadPolicyExchange { circle_id, update }
                })
            }
            WireMessage::ReplicaDeleteNotices(notices) => {
                let supports_spaces = self.peer_links.read().await.get(&from_peer)
                    .filter(|link| link.supports_delete_notices && !link.is_closed())?
                    .supports_spaces;
                let eng = Arc::clone(self);
                let _ = tokio::task::spawn_blocking(move || {
                    eng.receive_delete_notices(from_peer, supports_spaces, notices);
                }).await;
                None
            }
            WireMessage::ReplicaPush { state, live, bridge_source, revision_digest } => {
                let eng = Arc::clone(self);
                let res = tokio::task::spawn_blocking(move || {
                    eng.receive_replica_revision(from_peer, *state, live, bridge_source, revision_digest)
                })
                .await;
                match res {
                    Ok(Ok(reply)) => reply,
                    Ok(Err(error)) => {
                        warn!("rejected replica from {from_peer}: {error}");
                        None
                    }
                    Err(error) => {
                        warn!("replica worker aborted for {from_peer}: {error}");
                        None
                    }
                }
            }
            WireMessage::PushPaste(rec) => {
                // v1 did not distinguish history, scope, or live delivery (implicitly Personal Space).
                if !crate::spaces::can_sync_space_to_peer(
                    unisync_protocol::SpaceId::Personal,
                    self.local_allowed_spaces(),
                ) {
                    return None;
                }
                let eng = Arc::clone(self);
                let _ = tokio::task::spawn_blocking(move || {
                    match eng.storage.insert_or_merge_paste(&rec, &[], false) {
                        Ok(InsertOutcome::Inserted(saved) | InsertOutcome::PromotedExisting(saved)) => {
                            eng.clock.observe(saved.updated_hlc);
                            if matches!(saved.primary_type, PasteType::File | PasteType::Image) {
                                if let Err(error) = eng.storage.queue_clipboard_download(saved.id) {
                                    warn!("could not queue clipboard download: {error}");
                                }
                            }
                            eng.maybe_emit_remote_otp_event(&saved);
                            let _ = eng.events.send(EngineEvent::RemoteHistoryUpdated(saved));
                        }
                        Ok(_) => {}
                        Err(error) => warn!("rejected legacy paste from {from_peer}: {error}"),
                    }
                })
                .await;
                None
            }
            WireMessage::StateMutation(mutation) => {
                if let Some((_, peer)) = self.replica_peer(from_peer) {
                    let eng = Arc::clone(self);
                    let _ = tokio::task::spawn_blocking(move || {
                        if let Ok(true) = eng
                            .storage
                            .apply_legacy_remote_mutation(&mutation, peer.platform)
                        {
                            eng.clock.observe(mutation.hlc());
                            if matches!(mutation, PasteMutation::Delete { .. }) {
                                eng.request_delete_repair();
                            }
                            let _ = eng.events.send(EngineEvent::ItemMutated(mutation));
                        }
                    })
                    .await;
                }
                None
            }
            WireMessage::CircleUpdate(epoch) => {
                // Next epoch: verified + persisted before install. Anything else (gap, competing
                // head, older epoch) goes through authenticated chain reconciliation.
                let circle_id = epoch.body.circle_id;
                if let Err(e) = self
                    .apply_circle_sync(from_peer, circle_id, false, vec![epoch], None, CircleSyncMode::Push)
                    .await
                {
                    debug!("CircleUpdate from {from_peer} needs reconciliation: {e}");
                    if !matches!(e, EngineError::Circle(CircleError::CircleIdMismatch)) {
                        self.spawn_reconcile(from_peer, true);
                    }
                }
                None
            }
            WireMessage::CircleKeyRotation {
                circle_id,
                epoch,
                circle_secret_epoch_key,
            } => {
                // Legacy (v0.2.0) frame: bound by epoch number only.
                self.apply_key_offer(from_peer, |c| {
                    c.apply_legacy_rotation(circle_id, epoch, circle_secret_epoch_key, from_peer)
                });
                None
            }
            WireMessage::CircleKeyGrant(grant) => {
                self.apply_key_offer(from_peer, |c| c.apply_key_grant(&grant, from_peer));
                None
            }
            WireMessage::CircleSyncRequest {
                circle_id,
                head_epoch,
                head_hash,
                key_epoch_hash: _,
            } => {
                let self_id = self.device_id();
                let guard = self.circle.read().expect("circle lock");
                let c = guard.as_ref()?;
                if c.circle_id() != circle_id {
                    return None;
                }
                let (full_chain, epochs) = c.sync_payload_for(head_epoch, &head_hash);
                // Signed epochs are public; the key only goes to an active member of our head.
                let key_grant = if c.is_active_member(&from_peer) && c.is_active_member(&self_id) {
                    c.key_grant()
                } else {
                    None
                };
                Some(WireMessage::CircleSyncResponse {
                    circle_id,
                    full_chain,
                    epochs,
                    key_grant,
                })
            }
            WireMessage::CircleSyncResponse {
                circle_id,
                full_chain,
                epochs,
                key_grant,
            } => {
                // Unsolicited push from a peer whose branch is ahead of / beats ours.
                if let Err(e) = self
                    .apply_circle_sync(from_peer, circle_id, full_chain, epochs, key_grant, CircleSyncMode::Push)
                    .await
                {
                    debug!("ignored circle sync push from {from_peer}: {e}");
                }
                None
            }
            // Accept the legacy conversation without exposing history to clients
            // that cannot enforce its audience or distinguish it from live capture.
            WireMessage::SyncSummary { .. } => {
                if self.replica_peer(from_peer).is_some() {
                    self.legacy_replica_peers.lock().expect("legacy replicas").insert(from_peer);
                }
                None
            }
            WireMessage::PullBlobRequest {
                item_id,
                blob_hash,
                offset,
                length,
                ..
            } => {
                let supports_spaces = self
                    .peer_links
                    .read()
                    .await
                    .get(&from_peer)
                    .is_some_and(|link| link.supports_spaces);
                let eng = Arc::clone(self);
                let chunk = tokio::task::spawn_blocking(move || {
                    let _read = eng.storage.protect_clipboard_read(ClipboardReadTarget::Item(item_id));
                    let allowed = eng.replica_peer(from_peer).is_some_and(|(circle, peer)| {
                        eng.can_replicate_item_to_peer(item_id, &peer, supports_spaces)
                            .0
                            && eng
                                .storage
                                .may_serve_replica_blob(
                                    circle,
                                    from_peer,
                                    peer.platform,
                                    item_id,
                                    &blob_hash,
                                )
                                .unwrap_or(false)
                    });
                    if !allowed {
                        return None;
                    }
                    let paths = eng.storage.local_ref_paths(&blob_hash).unwrap_or_default();
                    let mut chunk = eng.blob_store.read_chunk(&blob_hash, None, offset, length);
                    for path in paths {
                        if chunk.is_ok() {
                            break;
                        }
                        chunk = eng
                            .blob_store
                            .read_chunk(&blob_hash, Some(&path), offset, length);
                    }
                    chunk.ok()
                })
                .await
                .ok()
                .flatten();
                match chunk {
                    Some((data, total_size, eof)) => Some(WireMessage::PullBlobChunk {
                        item_id,
                        blob_hash,
                        offset,
                        total_size,
                        data,
                        eof,
                    }),
                    None => Some(WireMessage::BlobNotFound { item_id, blob_hash }),
                }
            }
            WireMessage::FileTransferQuery {
                transfer_id,
                file_index,
            } => {
                let Some(lock) = self.transfers.receive_lock(transfer_id, from_peer) else {
                    return self
                        .transfers
                        .tombstone_query_reply(transfer_id, from_peer, file_index);
                };
                // If the sender is only polling offer acceptance while a file stream already holds
                // `receive_lock`, answer immediately from the committed snapshot instead of blocking
                // behind an active multi-GB transfer.
                let _guard = match lock.try_lock() {
                    Ok(guard) => guard,
                    Err(_) if file_index.is_none() => {
                        let snap = self.transfers.get_snapshot(transfer_id)?;
                        if snap.direction == TransferDirection::Incoming
                            && matches!(
                                snap.status,
                                TransferStatus::Transferring
                                    | TransferStatus::Completed
                                    | TransferStatus::Failed
                            )
                            && snap.save_dir.is_some()
                        {
                            return Some(WireMessage::FileTransferResponse {
                                transfer_id,
                                accepted: true,
                                reason: snap.error,
                                resume_offsets: Vec::new(),
                            });
                        }
                        tokio::time::timeout(std::time::Duration::from_secs(8), lock.lock())
                            .await
                            .ok()?
                    }
                    Err(_) => tokio::time::timeout(std::time::Duration::from_secs(8), lock.lock())
                        .await
                        .ok()?,
                };
                let transfers = Arc::clone(&self.transfers);
                tokio::task::spawn_blocking(move || {
                    if let Some(expired_reply) = transfers.expire_if_due(transfer_id, from_peer) {
                        return Some(expired_reply);
                    }
                    transfers.reconcile_install(transfer_id).ok()?;
                    let snap = transfers.get_snapshot(transfer_id)?;
                    if snap.direction != TransferDirection::Incoming {
                        return None;
                    }
                    if snap.status == TransferStatus::Offered {
                        return file_index.is_none().then_some(WireMessage::FileTransferAck {
                            transfer_id,
                            file_index: None,
                            ok: true,
                            error: None,
                        });
                    }
                    let accepted = matches!(
                        snap.status,
                        TransferStatus::Transferring
                            | TransferStatus::Completed
                            | TransferStatus::Failed
                    ) && snap.save_dir.is_some();
                    if let Some(index) = file_index.filter(|_| accepted) {
                        let entry = snap
                            .entries
                            .iter()
                            .find(|entry| entry.file_index == index && !entry.is_dir)?;
                        let completed = transfers.file_finished(transfer_id, index);
                        let offset = if completed {
                            entry.size_bytes
                        } else {
                            let path = transfers.partial_path(transfer_id, index)?;
                            std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
                        };
                        return Some(WireMessage::FileTransferCheckpoint {
                            transfer_id,
                            file_index: index,
                            offset,
                            completed,
                            resume_ready: true,
                        });
                    }
                    Some(WireMessage::FileTransferResponse {
                        transfer_id,
                        accepted,
                        reason: snap.error,
                        resume_offsets: Vec::new(),
                    })
                })
                .await
                .ok()?
            }
            WireMessage::FileTransferOffer {
                transfer_id,
                sender_device_id: _,
                sender_device_name,
                mut entries,
                total_bytes,
                note,
                created_at_ms: _,
            } => {
                match self.transfers.existing_offer_reply(transfer_id, from_peer) {
                    ExistingOfferAction::New => {}
                    ExistingOfferAction::Ignore => return None,
                    ExistingOfferAction::Reply(reply) => return Some(*reply),
                }
                let reject = |reason: &str| Some(WireMessage::FileTransferResponse {
                    transfer_id,
                    accepted: false,
                    reason: Some(reason.into()),
                    resume_offsets: Vec::new(),
                });
                let limit_error = if total_bytes > crate::transfer::MAX_TRANSFER_BYTES {
                    Some(crate::transfer::TRANSFER_SIZE_LIMIT_MESSAGE)
                } else if entries.len() > crate::transfer::MAX_TRANSFER_ENTRIES {
                    Some(crate::transfer::TRANSFER_ENTRY_LIMIT_MESSAGE)
                } else {
                    None
                };
                if let Some(reason) = limit_error {
                    let now = now_unix_ms();
                    self.emit_transfer_updated(TransferSnapshot {
                        transfer_id,
                        direction: TransferDirection::Incoming,
                        peer_device_id: from_peer,
                        peer_device_name: from_peer.to_hex()[..8].to_owned(),
                        total_files: entries.iter().filter(|entry| !entry.is_dir).count() as u32,
                        entries: Vec::new(),
                        completed_files: 0,
                        total_bytes,
                        transferred_bytes: 0,
                        bytes_per_sec: 0,
                        eta_secs: None,
                        current_file: None,
                        status: TransferStatus::Declined,
                        note: None,
                        save_dir: None,
                        saved_paths: Vec::new(),
                        error: Some(reason.into()),
                        created_at_ms: now,
                        updated_at_ms: now,
                    });
                    return reject(reason);
                }
                let mut indices = std::collections::HashSet::new();
                let size = entries.iter().try_fold(0u64, |sum, entry| {
                    if !indices.insert(entry.file_index)
                        || (entry.is_dir && entry.size_bytes != 0)
                    {
                        return None;
                    }
                    sum.checked_add(entry.size_bytes)
                });
                if size != Some(total_bytes) || entries.is_empty() {
                    return reject("invalid transfer manifest");
                }
                let renamed = match crate::transfer::prepare_incoming_names(&mut entries, cfg!(windows)) {
                    Ok(renamed) => renamed,
                    Err(reason) => return reject(reason),
                };
                let auto_accept = self.transfers.auto_accept_from_circle()
                    && total_bytes <= crate::transfer::MAX_AUTO_ACCEPT_BYTES
                    && !entries.iter().any(crate::transfer::requires_transfer_confirmation);
                let total_files = entries.iter().filter(|e| !e.is_dir).count() as u32;
                let now = now_unix_ms();
                let resolved_peer_name = self
                    .member_profile(from_peer)
                    .map(|m| m.device_name)
                    .ok()
                    .filter(|n| !n.trim().is_empty())
                    .or_else(|| {
                        unisync_protocol::validate_device_name(&sender_device_name).ok()
                    })
                    .unwrap_or_else(|| from_peer.to_hex()[..8].to_string());
                let snapshot = TransferSnapshot {
                    transfer_id,
                    direction: TransferDirection::Incoming,
                    peer_device_id: from_peer,
                    peer_device_name: resolved_peer_name,
                    entries,
                    total_files,
                    completed_files: 0,
                    total_bytes,
                    transferred_bytes: 0,
                    bytes_per_sec: 0,
                    eta_secs: None,
                    current_file: None,
                    status: TransferStatus::Offered,
                    note: crate::transfer::append_transfer_note(note.map(|mut text| {
                        text.truncate(text.floor_char_boundary(2048));
                        text
                    }), "Renamed paths include", &renamed),
                    save_dir: None,
                    saved_paths: Vec::new(),
                    error: None,
                    created_at_ms: now,
                    updated_at_ms: now,
                };
                let inserted = {
                    let transfers = Arc::clone(&self.transfers);
                    let snap_clone = snapshot.clone();
                    tokio::task::spawn_blocking(move || transfers.insert_incoming(snap_clone))
                        .await
                        .map_err(|e| StorageError::Corrupt(e.to_string()))
                        .and_then(|r| r)
                };
                match inserted {
                    Ok(true) => {}
                    Ok(false) => {
                        return match self.transfers.existing_offer_reply(transfer_id, from_peer) {
                            ExistingOfferAction::Reply(reply) => Some(*reply),
                            ExistingOfferAction::New | ExistingOfferAction::Ignore => None,
                        };
                    }
                    Err(error) => {
                        warn!("persist incoming offer: {error}");
                        return Some(WireMessage::FileTransferResponse {
                            transfer_id,
                            accepted: false,
                            reason: Some("could not record file offer".into()),
                            resume_offsets: Vec::new(),
                        });
                    }
                }
                self.emit_transfer_updated(snapshot);

                if auto_accept {
                    let eng = self.clone();
                    tokio::spawn(async move {
                        if let Err(error) = eng.accept_transfer(transfer_id, None).await {
                            if let Some(snapshot) = eng.transfers.update_state(transfer_id, |state| {
                                if state.snapshot.status == TransferStatus::Offered {
                                    state.snapshot.error = Some(error.to_string());
                                }
                            }) {
                                eng.emit_transfer_updated(snapshot);
                            }
                        }
                    });
                }
                Some(WireMessage::FileTransferAck {
                    transfer_id,
                    file_index: None,
                    ok: true,
                    error: None,
                })
            }
            WireMessage::FileTransferResponse {
                transfer_id,
                accepted,
                reason,
                resume_offsets,
            } => {
                if !self.transfers.get_snapshot(transfer_id).is_some_and(|s| {
                    s.peer_device_id == from_peer && s.direction == TransferDirection::Outgoing
                }) {
                    return None;
                }
                self.transfers.mark_offer_confirmed(transfer_id);
                self.transfers.deliver_offer_response(
                    transfer_id,
                    OfferDecision {
                        accepted,
                        reason,
                        resume_offsets,
                    },
                );
                None
            }
            WireMessage::FileTransferCancel {
                transfer_id,
                reason,
            } => {
                let cancelled = if let Some(snapshot) = self.transfers.get_snapshot(transfer_id) {
                    if snapshot.peer_device_id != from_peer {
                        return None;
                    }
                    let (_, snap) = self.transfers.mark_cancelled(transfer_id, reason, false)?;
                    self.emit_transfer_updated(snap);
                    true
                } else {
                    self.transfers.record_early_cancel(transfer_id, from_peer, reason)
                };
                cancelled.then_some(WireMessage::FileTransferAck {
                    transfer_id,
                    file_index: None,
                    ok: true,
                    error: None,
                })
            }
            msg @ WireMessage::PersonalUserIdentitySync { .. } => {
                self.handle_personal_user_identity_sync(&msg);
                None
            }
            _ => None,
        }
    }

    // -------------------------------------------------------------------------
    // Circle chain reconciliation (missed epochs, competing heads, key recovery)
    // -------------------------------------------------------------------------

    /// Transport registration hook: authenticated circle catch-up with `peer_id` over its live
    /// session (call after the link is in `peer_links` and the remote can serve streams).
    ///
    /// Sends `CircleSyncRequest` on a fresh bidirectional stream, verifies the returned suffix /
    /// full chain signature-by-signature, resolves competing heads deterministically, re-signs
    /// sticky revocations from an orphaned branch, installs a hash-bound key grant, persists the
    /// result BEFORE installing it, then revokes every live session the new head no longer
    /// authorizes. If the peer is behind or on the losing branch, our chain is pushed to it.
    /// If the current key is still missing afterwards, the other live members are asked.
    pub async fn reconcile_circle_with_peer(
        self: &Arc<Self>,
        peer_id: DeviceId,
    ) -> Result<CircleReconcileOutcome, EngineError> {
        self.reconcile_with_peer_inner(peer_id, true).await
    }

    async fn reconcile_with_peer_inner(
        self: &Arc<Self>,
        peer_id: DeviceId,
        recover_key_from_others: bool,
    ) -> Result<CircleReconcileOutcome, EngineError> {
        let Some(_inflight) = ReconcileInflight::acquire(&self.reconcile_inflight, peer_id) else {
            let (circle_id, epoch) = self.circle_id_and_epoch()?;
            return Ok(CircleReconcileOutcome {
                merge: None,
                key_status: self.circle_key_status().unwrap_or(KeyStatus::Stale),
                circle_id,
                epoch,
                replayed_epochs: 0,
                self_revoked: false,
                sessions_closed: 0,
            });
        };
        let link = self
            .peer_links
            .read()
            .await
            .get(&peer_id)
            .cloned()
            .ok_or_else(|| EngineError::State(format!("peer {peer_id} has no live session")))?;
        let request = {
            let guard = self.circle.read().expect("circle lock");
            let c = guard
                .as_ref()
                .ok_or_else(|| EngineError::State("no active circle".into()))?;
            WireMessage::CircleSyncRequest {
                circle_id: c.circle_id(),
                head_epoch: c.current_epoch(),
                head_hash: c.head_hash()?,
                key_epoch_hash: c.key_epoch_hash(),
            }
        };
        let response = tokio::time::timeout(std::time::Duration::from_secs(15), async {
            let (mut send, mut recv) = self.open_bi_on_link(&link).await?;
            send.write_wire(&request).await?;
            let resp = recv.read_wire().await?;
            send.finish().await;
            Ok::<_, EngineError>(resp)
        })
        .await
        .map_err(|_| EngineError::State("circle reconcile timed out".into()))??;

        match response {
            Some(WireMessage::CircleSyncResponse {
                circle_id,
                full_chain,
                epochs,
                key_grant,
            }) => {
                let outcome = self
                    .apply_circle_sync(peer_id, circle_id, full_chain, epochs, key_grant, CircleSyncMode::Exchange)
                    .await?;
                if recover_key_from_others
                    && outcome.key_status == KeyStatus::Stale
                    && !outcome.self_revoked
                {
                    let others: Vec<DeviceId> = self
                        .peer_links
                        .read()
                        .await
                        .keys()
                        .filter(|id| **id != peer_id)
                        .cloned()
                        .collect();
                    for other in others {
                        self.spawn_reconcile(other, false);
                    }
                }
                Ok(outcome)
            }
            Some(_) => Err(EngineError::State(
                "unexpected reply to CircleSyncRequest".into(),
            )),
            None => Err(EngineError::State(
                "peer closed the circle reconcile stream (peer may predate circle sync)".into(),
            )),
        }
    }

    /// Spawns a reconcile without making the calling future recursive.
    fn spawn_reconcile(self: &Arc<Self>, peer_id: DeviceId, recover_key_from_others: bool) {
        let eng = self.clone();
        let fut: Pin<Box<dyn Future<Output = ()> + Send>> = Box::pin(async move {
            if let Err(e) = eng
                .reconcile_with_peer_inner(peer_id, recover_key_from_others)
                .await
            {
                debug!("circle reconcile with {peer_id} failed: {e}");
            }
        });
        tokio::spawn(fut);
    }

    fn circle_key_status(&self) -> Option<KeyStatus> {
        self.circle
            .read()
            .expect("circle lock")
            .as_ref()
            .map(|c| c.key_status())
    }

    /// Freshness of the local circle key (`Stale` = a rotation was missed and not yet recovered).
    pub fn circle_key_freshness(&self) -> Option<KeyStatus> {
        self.circle_key_status()
    }

    /// Verifies + merges a remote chain (and optional key grant) from authenticated `from_peer`.
    async fn apply_circle_sync(
        self: &Arc<Self>,
        from_peer: DeviceId,
        circle_id: CircleId,
        full_chain: bool,
        epochs: Vec<CircleEpoch>,
        key_grant: Option<CircleKeyGrant>,
        mode: CircleSyncMode,
    ) -> Result<CircleReconcileOutcome, EngineError> {
        let self_id = self.device_id();
        let (merge, replayed, self_revoked, changed, peer_push, gossip_epochs, active_members, info) = {
            let mut guard = self.circle.write().expect("circle lock");
            let current = guard
                .as_ref()
                .ok_or_else(|| EngineError::State("no active circle".into()))?;
            if current.circle_id() != circle_id {
                return Err(CircleError::CircleIdMismatch.into());
            }
            let mut next = current.clone();
            let merge = next.merge_remote_chain(&epochs, full_chain)?;
            if mode == CircleSyncMode::RevocationOnly
                && (next.is_active_member(&self_id) || !next.is_revoked(&self_id))
            {
                return Err(EngineError::State("peer did not prove local revocation".into()));
            }
            // Key grants are judged against the merged chain (hash-bound to its rotation epoch).
            let key_res = key_grant
                .as_ref()
                .map(|g| next.apply_key_grant(g, from_peer));

            let mut replayed: Vec<(CircleEpoch, bool)> = Vec::new();
            if let ChainMerge::SwitchedFork { orphaned, .. } = &merge {
                if next.is_active_member(&self_id) {
                    for op in next.replay_plan(orphaned, self_id) {
                        match op {
                            ReplayOp::Revoke { target, reason } => {
                                if next.is_active_member(&target) {
                                    let (ep, _) = next.revoke_member(&self.identity, target, reason)?;
                                    replayed.push((ep, true));
                                }
                            }
                            ReplayOp::Add(member) => {
                                if let Err(reason) = self.connectivity.validate_profile(
                                    &self.storage,
                                    &next,
                                    self_id,
                                    &member,
                                ) {
                                    warn!(
                                        "skipping incompatible orphaned Circle operation: {reason}"
                                    );
                                    continue;
                                }
                                let ep = next.add_member(&self.identity, member)?;
                                replayed.push((ep, false));
                            }
                            ReplayOp::UpdateProfile(profile) => {
                                if let Err(reason) = self.connectivity.validate_profile(
                                    &self.storage,
                                    &next,
                                    self_id,
                                    &profile,
                                ) {
                                    warn!(
                                        "skipping incompatible orphaned Circle operation: {reason}"
                                    );
                                    continue;
                                }
                                let ep = next.update_profile(&self.identity, profile)?;
                                replayed.push((ep, false));
                            }
                        }
                    }
                }
            }

            let self_revoked = next.is_revoked(&self_id) && !next.is_active_member(&self_id);
            if self_revoked {
                next = CircleManager::create(&self.identity, self.local_profile())?;
            }
            let changed = merge.changed_local()
                || matches!(key_res, Some(KeyApply::Installed))
                || !replayed.is_empty()
                || self_revoked;
            let gossip_epochs: Vec<CircleEpoch> = if mode == CircleSyncMode::Push && !self_revoked {
                if let ChainMerge::FastForward { applied } = merge {
                    let chain = &next.snapshot().epoch_chain;
                    chain[chain.len().saturating_sub(applied)..].to_vec()
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            };
            let peer_push = if merge.peer_needs_ours() && !self_revoked {
                let grant = if next.is_active_member(&from_peer) {
                    next.key_grant()
                } else {
                    None
                };
                Some((next.snapshot().epoch_chain.clone(), grant))
            } else {
                None
            };
            if self_revoked {
                self.save_revoked_personal_circle(next.snapshot())?;
            } else if changed {
                // Atomic persistence: nothing is installed (or acknowledged) unless durable.
                self.storage.save_circle_snapshot(next.snapshot())?;
            }
            let active_members = next.active_members().to_vec();
            let info = (
                next.circle_id(),
                next.current_epoch(),
                active_members.len(),
                next.key_status(),
            );
            // Install even when unchanged so buffered out-of-order key grants are retained.
            *guard = Some(next);
            (
                merge,
                replayed,
                self_revoked,
                changed,
                peer_push,
                gossip_epochs,
                active_members,
                info,
            )
        };
        let (new_circle_id, epoch, member_count, key_status) = info;

        // 1. Re-signed epochs reach every live session (a soon-to-be-cut device learns its
        //    revocation) BEFORE unauthorized sessions are dropped.
        for (ep, _) in &replayed {
            self.broadcast_wire_message(&WireMessage::CircleUpdate(ep.clone()), false)
                .await;
        }
        // 2. Revoke every live session not authorized by the adopted head.
        let sessions_closed = self.enforce_live_membership().await;
        // 2b. Gossip fast-forwarded epochs concurrently to other connected circle peers (multi-hop mesh).
        if !gossip_epochs.is_empty() {
            let other_links: Vec<ActivePeerLink> = self
                .peer_links
                .read()
                .await
                .values()
                .filter(|link| link.device_id != from_peer && !link.is_closed())
                .cloned()
                .collect();
            if !other_links.is_empty() {
                let mut fanout = tokio::task::JoinSet::new();
                for link in other_links {
                    let eng = self.clone();
                    let epochs = gossip_epochs.clone();
                    fanout.spawn(async move {
                        for ep in epochs {
                            let _ = eng.send_via_link(&link, &WireMessage::CircleUpdate(ep)).await;
                        }
                    });
                }
                while fanout.join_next().await.is_some() {}
            }
        }
        // 3. A rotated key only goes to the remaining authorized sessions.
        if replayed.iter().any(|(_, rotated)| *rotated) {
            self.send_current_key_to_live_members().await;
        }
        // 4. Peer behind / on the losing branch: push our chain (+ key when entitled).
        if let Some((chain, grant)) = peer_push {
            self.send_to_peer(
                from_peer,
                &WireMessage::CircleSyncResponse {
                    circle_id: new_circle_id,
                    full_chain: true,
                    epochs: chain,
                    key_grant: grant,
                },
            )
            .await;
        }
        if changed {
            self.update_discovered_member_names(&active_members);
            let _ = self.events.send(EngineEvent::CircleUpdated {
                circle_id: new_circle_id,
                epoch,
                member_count,
            });
            self.mailbox_wake.notify_one();
        }
        // 5. Delivery recovery: still missing the current key -> ask this peer explicitly.
        if mode == CircleSyncMode::Push && key_status == KeyStatus::Stale && !self_revoked {
            self.spawn_reconcile(from_peer, true);
        }
        Ok(CircleReconcileOutcome {
            merge: Some(merge),
            key_status,
            circle_id: new_circle_id,
            epoch,
            replayed_epochs: replayed.len(),
            self_revoked,
            sessions_closed,
        })
    }

    /// Applies a key offer on a copy; persists before install when a key is installed.
    fn apply_key_offer<F>(self: &Arc<Self>, from_peer: DeviceId, offer: F) -> KeyApply
    where
        F: FnOnce(&mut CircleManager) -> KeyApply,
    {
        let res = {
            let mut guard = self.circle.write().expect("circle lock");
            let Some(current) = guard.as_ref() else {
                return KeyApply::Rejected("no active circle");
            };
            let mut next = current.clone();
            let res = offer(&mut next);
            if res == KeyApply::Installed && self.storage.save_circle_snapshot(next.snapshot()).is_err()
            {
                return KeyApply::Rejected("failed to persist rotated key");
            }
            if matches!(res, KeyApply::Installed | KeyApply::Buffered) {
                *guard = Some(next);
            }
            res
        };
        match &res {
            // Key for a rotation epoch we have not seen: we missed epochs, catch up.
            KeyApply::Buffered => self.spawn_reconcile(from_peer, true),
            KeyApply::Rejected(reason) => debug!("rejected circle key from {from_peer}: {reason}"),
            _ => {}
        }
        res
    }

    /// Sends the current key (hash-bound grant + legacy frame for v0.2.0 peers) directly and
    /// concurrently to every live session authorized by the current head. Never uploaded to the relay.
    async fn send_current_key_to_live_members(self: &Arc<Self>) {
        let grant = {
            let guard = self.circle.read().expect("circle lock");
            guard.as_ref().and_then(|c| c.key_grant().map(|g| (g, c.clone())))
        };
        let Some((grant, circle)) = grant else {
            return;
        };
        let legacy = WireMessage::CircleKeyRotation {
            circle_id: grant.circle_id,
            epoch: grant.key_epoch,
            circle_secret_epoch_key: grant.circle_secret_epoch_key,
        };
        let msg = WireMessage::CircleKeyGrant(grant);
        let links: Vec<ActivePeerLink> = self
            .peer_links
            .read()
            .await
            .values()
            .filter(|link| !link.is_closed() && circle.is_active_member(&link.device_id))
            .cloned()
            .collect();
        let mut fanout = tokio::task::JoinSet::new();
        for link in links {
            let eng = self.clone();
            let msg = msg.clone();
            let legacy = legacy.clone();
            fanout.spawn(async move {
                let _ = eng.send_via_link(&link, &msg).await;
                let _ = eng.send_via_link(&link, &legacy).await;
            });
        }
        while fanout.join_next().await.is_some() {}
    }

    /// Closes every live session whose device is not an active member of the current head
    /// (all of them when this device itself is no longer a member). Returns the count.
    ///
    /// While this device is still a member, each cut-off session first receives the adopted
    /// signed chain (never the key) so the peer learns its revocation instead of retrying.
    pub async fn enforce_live_membership(&self) -> usize {
        let self_id = self.device_id();
        self.transfers.remove_unauthorized();
        let removed = {
            let mut links = self.peer_links.write().await;
            let guard = self.circle.read().expect("circle lock");
            let circle = guard.as_ref().filter(|c| c.is_active_member(&self_id));
            let ids: Vec<_> = links.keys().copied()
                .filter(|id| !circle.is_some_and(|c| c.is_active_member(id))).collect();
            ids.into_iter().filter_map(|id| {
                let link = links.remove(&id)?;
                let notice = circle.and_then(|c| c.revocation_for(id).map(|(_, epochs)| {
                    WireMessage::CircleSyncResponse {
                        circle_id: c.circle_id(), full_chain: true, epochs: epochs.to_vec(), key_grant: None,
                    }
                }));
                Some((link, notice))
            }).collect::<Vec<_>>()
        };
        for (link, notice) in &removed {
            if let Some(notice) = notice {
                self.send_and_await_delivery(link, notice, std::time::Duration::from_secs(2)).await;
            }
            if let Some(q) = &link.quic {
                q.close(1u32.into(), b"revoked");
            }
            #[cfg(feature = "iroh-transport")]
            if let Some(i) = &link.iroh {
                i.close(1u32.into(), b"revoked");
            }
            let _ = self.events.send(EngineEvent::PeerDisconnected {
                device_id: link.device_id,
            });
        }
        removed.len()
    }

    /// Writes one frame on a fresh stream and waits (bounded) until the peer has consumed it,
    /// so a connection close right after cannot discard it in flight.
    async fn send_and_await_delivery(
        &self,
        link: &ActivePeerLink,
        msg: &WireMessage,
        wait: std::time::Duration,
    ) {
        let _ = tokio::time::timeout(wait, async {
            if let Ok((mut send, mut recv)) = self.open_bi_on_link(link).await {
                if send.write_wire(msg).await.is_ok() {
                    send.finish().await;
                    // The receiver finishes its reply (or closes the connection on
                    // self-removal) only after the membership change is persisted.
                    let _ = recv.read_wire().await;
                }
            }
        })
        .await;
    }

    async fn broadcast_wire_message(self: &Arc<Self>, msg: &WireMessage, skip_apple_peers: bool) {
        let links: Vec<ActivePeerLink> = self
            .peer_links
            .read()
            .await
            .values()
            .filter(|link| {
                !link.is_closed()
                    && self
                        .replica_peer(link.device_id)
                        .is_some_and(|(_, peer)| !skip_apple_peers || !peer.platform.is_apple())
            })
            .cloned()
            .collect();
        if links.is_empty() {
            return;
        }
        let mut fanout = tokio::task::JoinSet::new();
        for link in links {
            let eng = self.clone();
            let msg = msg.clone();
            fanout.spawn(async move {
                let _ = eng.send_via_link(&link, &msg).await;
            });
        }
        while fanout.join_next().await.is_some() {}
    }

    async fn send_to_peer(&self, peer_id: DeviceId, msg: &WireMessage) {
        let link = self.peer_links.read().await.get(&peer_id).cloned();
        if let Some(link) = link {
            let _ = self.send_via_link(&link, msg).await;
        }
    }

    async fn send_via_link(
        &self,
        link: &ActivePeerLink,
        msg: &WireMessage,
    ) -> Result<(), NetworkError> {
        // Both on-connect and profile-edit identity sync use this path.
        if !link.supports_spaces && matches!(msg, WireMessage::PersonalUserIdentitySync { .. }) {
            return Ok(());
        }
        if let Some(conn) = &link.quic {
            return self.send_quic_message(conn, msg).await;
        }
        #[cfg(feature = "iroh-transport")]
        if let Some(conn) = &link.iroh {
            return self.send_iroh_message(conn, msg).await;
        }
        Err(NetworkError::Quic("no active transport on link".into()))
    }

    #[cfg(feature = "iroh-transport")]
    async fn send_iroh_message(
        &self,
        conn: &iroh::endpoint::Connection,
        msg: &WireMessage,
    ) -> Result<(), NetworkError> {
        const CTRL_IO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
        tokio::time::timeout(CTRL_IO_TIMEOUT, async {
            let (mut send, _recv) = conn
                .open_bi()
                .await
                .map_err(|e| NetworkError::Quic(e.to_string()))?;
            let _ = send.set_priority(crate::transfer::STREAM_PRIORITY_URGENT);
            write_iroh_message(&mut send, msg).await?;
            let _ = send.finish();
            Ok(())
        })
        .await
        .map_err(|_| NetworkError::Quic("iroh control send timed out".into()))?
    }

    async fn send_quic_message(
        &self,
        conn: &quinn::Connection,
        msg: &WireMessage,
    ) -> Result<(), NetworkError> {
        const CTRL_IO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
        tokio::time::timeout(CTRL_IO_TIMEOUT, async {
            let (mut send, _recv) = conn
                .open_bi()
                .await
                .map_err(|e| NetworkError::Quic(e.to_string()))?;
            let _ = send.set_priority(crate::transfer::STREAM_PRIORITY_URGENT);
            write_wire_message(&mut send, msg).await?;
            let _ = send.finish();
            Ok(())
        })
        .await
        .map_err(|_| NetworkError::Quic("QUIC control send timed out".into()))?
    }

    fn circle_id_and_epoch(&self) -> Result<(CircleId, u64), EngineError> {
        let guard = self.circle.read().expect("circle lock");
        let c = guard
            .as_ref()
            .ok_or_else(|| EngineError::State("no active circle".into()))?;
        Ok((c.circle_id(), c.current_epoch()))
    }

    async fn process_due_tasks(self: &Arc<Self>) -> Result<(), EngineError> {
        let tasks = self.storage.claim_due_tasks(now_unix_ms(), 10)?;
        for task in tasks {
            let res: Result<(), EngineError> = match task.kind {
                TaskKind::DeferredDelete {
                    item_id,
                    local_only,
                } => {
                    self.delete_item(item_id, local_only).await.map(|_| ())
                }
                TaskKind::BlobGc => self.run_gc().map(|_| ()),
                TaskKind::SyncPushPaste { .. }
                | TaskKind::SyncPushMutation { .. }
                | TaskKind::RelayUploadEnvelope { .. } => Ok(()),
            };
            match res {
                Ok(()) => self.storage.complete_task(task.id)?,
                Err(_) if task.attempts < 5 => {
                    let backoff = 2_000u64 * (1u64 << task.attempts.min(5));
                    self.storage.retry_task(task.id, backoff)?;
                }
                Err(err) => {
                    warn!(
                        task_id = task.id,
                        kind = ?task.kind,
                        attempts = task.attempts,
                        error = %err,
                        "dropping durable task after max retry attempts"
                    );
                    self.storage.complete_task(task.id)?;
                }
            }
        }
        Ok(())
    }
}

/// Splits `hostname:port` (not an IP literal; those parse as `SocketAddr`).
fn split_host_port(target: &str) -> Option<(&str, u16)> {
    let (host, port) = target.rsplit_once(':')?;
    let port: u16 = port.parse().ok()?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.is_empty() || (host.contains(':') && host.parse::<IpAddr>().is_err()) {
        return None;
    }
    Some((host, port))
}

fn utf8_prefix_bytes(s: &str, max_bytes: usize) -> Vec<u8> {
    if s.len() <= max_bytes {
        return s.as_bytes().to_vec();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s.as_bytes()[..end].to_vec()
}

fn prepare_clipboard_partial(
    root: &Path, name: &str, expected: u64, budget: u64, resumes: &AttachmentResumes,
) -> std::io::Result<Option<PathBuf>> {
    std::fs::create_dir_all(root)?;
    let fits = reclaim_clipboard_partials(std::fs::read_dir(root)?, name, expected, budget, resumes)?;
    Ok(fits.then(|| root.join(name)))
}

fn reclaim_clipboard_partials(
    entries: impl IntoIterator<Item = std::io::Result<std::fs::DirEntry>>,
    name: &str,
    expected: u64,
    budget: u64,
    resumes: &AttachmentResumes,
) -> std::io::Result<bool> {
    let mut other_parts = Vec::new();
    let mut other_bytes = resumes.iter()
        .filter(|(part, (lock, _))| part.as_str() != name && lock.strong_count() > 0)
        .map(|(_, (_, size))| *size)
        .fold(0u64, u64::saturating_add);
    for entry in entries {
        let entry = entry?;
        let file_name = entry.file_name();
        if file_name == name {
            continue;
        }
        if file_name.to_str().and_then(|part| resumes.get(part))
            .is_some_and(|(lock, _)| lock.strong_count() > 0)
        {
            continue;
        }
        let path = entry.path();
        let owned = path.extension().is_some_and(|ext| ext == "part")
            && path.file_stem().and_then(|stem| stem.to_str()).and_then(|stem| stem.rsplit_once('-'))
                .is_some_and(|(id, hash)| Uuid::parse_str(id).is_ok() && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()));
        if !owned {
            continue;
        }
        // A finished download can rename its partial and release its reservation
        // after read_dir has captured the entry.
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if !metadata.is_file() {
            continue;
        }
        let modified = metadata.modified()?;
        if modified.elapsed().is_ok_and(|age| age >= std::time::Duration::from_secs(86_400)) {
            remove_clipboard_partial(&path)?;
            continue;
        }
        other_bytes = other_bytes.saturating_add(metadata.len());
        other_parts.push((modified, metadata.len(), path));
    }
    other_parts.sort_unstable();
    for (_, size, path) in other_parts {
        if other_bytes.saturating_add(expected) <= budget {
            break;
        }
        remove_clipboard_partial(&path)?;
        other_bytes -= size;
    }
    Ok(other_bytes.saturating_add(expected) <= budget)
}

fn remove_clipboard_partial(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn join_relative_path(base: &Path, relative_path: &str) -> PathBuf {
    let mut out = base.to_path_buf();
    for seg in relative_path.split('/') {
        #[cfg(windows)]
        if !unisync_protocol::valid_windows_file_name(seg) {
            let hash = blake3::hash(seg.as_bytes()).to_hex();
            let (stem, extension) = seg.rsplit_once('.').filter(|(_, ext)| {
                !ext.is_empty() && ext.len() <= 12 && ext.bytes().all(|b| b.is_ascii_alphanumeric())
            }).unwrap_or((seg, ""));
            let name: String = stem.chars().map(|c| {
                if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }
            }).take(60).collect();
            let extension = if extension.is_empty() { String::new() } else { format!(".{extension}") };
            out.push(format!("{name}-{}{extension}", &hash[..16]));
            continue;
        }
        out.push(seg);
    }
    out
}

async fn send_via_link_static(link: &ActivePeerLink, msg: &WireMessage) -> Result<(), NetworkError> {
    let wait = std::time::Duration::from_secs(5);
    if let Some(conn) = &link.quic {
        let (mut send, mut recv) = tokio::time::timeout(wait, conn.open_bi())
            .await
            .map_err(|_| NetworkError::Quic("open_bi timed out".into()))?
            .map_err(|e| NetworkError::Quic(e.to_string()))?;
        let _ = send.set_priority(crate::transfer::STREAM_PRIORITY_URGENT);
        tokio::time::timeout(wait, write_wire_message(&mut send, msg))
            .await
            .map_err(|_| NetworkError::Quic("write_wire_message timed out".into()))??;
        let _ = send.finish();
        // Wait briefly for the peer to process the stream and close its half so dropping
        // `recv` never aborts delivery with STOP_SENDING.
        let _ = tokio::time::timeout(wait, read_wire_message(&mut recv)).await;
        return Ok(());
    }
    #[cfg(feature = "iroh-transport")]
    if let Some(conn) = &link.iroh {
        let (mut send, mut recv) = tokio::time::timeout(wait, conn.open_bi())
            .await
            .map_err(|_| NetworkError::Quic("iroh open_bi timed out".into()))?
            .map_err(|e| NetworkError::Quic(e.to_string()))?;
        let _ = send.set_priority(crate::transfer::STREAM_PRIORITY_URGENT);
        tokio::time::timeout(wait, write_iroh_message(&mut send, msg))
            .await
            .map_err(|_| NetworkError::Quic("write_iroh_message timed out".into()))??;
        let _ = send.finish();
        let _ = tokio::time::timeout(wait, read_iroh_message(&mut recv)).await;
        return Ok(());
    }
    Err(NetworkError::Quic("no active transport on link".into()))
}

/// Network-level failures move on to the next pairing route; protocol / credential / crypto
/// failures (wrong PIN, consumed credential, lockout, cancel) are terminal.
fn is_retryable_pairing_error(e: &EngineError) -> bool {
    matches!(e, EngineError::Network(_) | EngineError::Io(_))
}

async fn finish_and_drain(send: &mut PeerSendStream, wait: std::time::Duration) {
    match send {
        PeerSendStream::Quic(s) => {
            let _ = s.finish();
            let _ = tokio::time::timeout(wait, s.stopped()).await;
        }
        #[cfg(feature = "iroh-transport")]
        PeerSendStream::Iroh(s) => {
            let _ = s.finish();
            let _ = tokio::time::timeout(wait, s.stopped()).await;
        }
    }
}

const STALE_CIRCLE_KEY: &str =
    "The other device must sync with its own Circle before it can add a device.";

/// What an unapproved device is told. Internal error text stays in the local log.
fn public_pairing_reason(error: &PairingError) -> String {
    match error {
        PairingError::Rejected(reason) => reason,
        PairingError::LockedOut => {
            "Pairing is locked on the other device after too many attempts. Reset it there."
        }
        PairingError::CredentialConsumed => {
            "The pairing code was already used or has expired. Show a new code on the other device."
        }
        PairingError::VersionMismatch { .. } => {
            "These devices use different pairing versions. Update UniSync on both."
        }
        PairingError::ConfirmMismatch => "The pairing code did not match.",
        _ => "The other device could not complete pairing.",
    }
    .to_string()
}

/// Text from a device that is not trusted yet, made safe to show.
fn readable_peer_reason(reason: &str) -> String {
    let clean: String = reason
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    if clean.trim().is_empty() {
        "The other device cancelled pairing.".into()
    } else {
        clean
    }
}

fn membership_tag(circle: Option<&CircleManager>) -> String {
    circle.map(CircleManager::membership_tag).unwrap_or_default()
}

async fn send_pairing_cancel(send: &mut PeerSendStream, session_id: [u8; 16], reason: String) {
    let _ = send
        .write_wire(&WireMessage::Pairing(PairingMessage::Cancel(PairingCancel {
            session_id,
            reason,
        })))
        .await;
    finish_and_drain(send, std::time::Duration::from_secs(2)).await;
}

const OTP_CONFIG_FILENAME: &str = "otp_config.json";

fn load_otp_config_file(data_dir: &Path) -> OtpConfig {
    let path = data_dir.join(OTP_CONFIG_FILENAME);
    let disabled = || OtpConfig { enabled: false, ..OtpConfig::default() };
    match std::fs::read(&path) {
        Ok(raw) => match serde_json::from_slice::<OtpConfig>(&raw) {
            Ok(config) => config.sanitized(),
            Err(_) => {
                use std::io::Write;

                let backup = path.with_extension("json.corrupt");
                let result = tempfile::NamedTempFile::new_in(data_dir).and_then(|mut file| {
                    file.write_all(&raw)?;
                    file.as_file().sync_all()?;
                    file.persist_noclobber(backup).map_err(|error| error.error)?;
                    Ok(())
                });
                if let Err(error) = result {
                    if error.kind() != std::io::ErrorKind::AlreadyExists {
                        warn!("could not back up invalid OTP settings");
                    }
                }
                warn!("OTP detection is paused because the local settings file is invalid");
                disabled()
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => OtpConfig::default(),
        Err(_) => {
            warn!("OTP detection is paused because the local settings file could not be read");
            disabled()
        }
    }
}

#[cfg(test)]
#[test]
fn invalid_otp_settings_pause_detection_and_preserve_the_original() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(OTP_CONFIG_FILENAME);
    let malformed = br#"{"enabled":true,"suppressed_senders":["#;
    std::fs::write(&path, malformed).unwrap();
    assert!(!load_otp_config_file(dir.path()).enabled);
    assert_eq!(std::fs::read(path.with_extension("json.corrupt")).unwrap().as_slice(), malformed.as_slice());
    assert!(!load_otp_config_file(dir.path()).enabled);
}

fn save_otp_config_file(data_dir: &Path, cfg: &OtpConfig) -> Result<(), EngineError> {
    std::fs::create_dir_all(data_dir)?;
    let path = data_dir.join(OTP_CONFIG_FILENAME);
    let json = serde_json::to_vec_pretty(cfg)
        .map_err(|e| EngineError::State(format!("failed serializing otp_config.json: {e}")))?;
    let tmp = data_dir.join(format!(".{OTP_CONFIG_FILENAME}.{}.tmp", Uuid::new_v4()));
    {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp)?;
        file.write_all(&json)?;
        file.sync_all()?;
    }
    if let Err(err) = std::fs::rename(&tmp, &path) {
        #[cfg(windows)]
        {
            let _ = std::fs::remove_file(&path);
            if std::fs::rename(&tmp, &path).is_ok() {
                return Ok(());
            }
        }
        let _ = std::fs::remove_file(&tmp);
        return Err(EngineError::Io(err));
    }
    Ok(())
}

fn build_local_profile(
    identity: &DeviceIdentity,
    config: &EngineConfig,
    bound: SocketAddr,
    iroh_node_id: Option<String>,
    allowed_spaces: u8,
) -> DeviceProfile {
    let endpoints = if bound.ip().is_unspecified() {
        enumerate_ranked_endpoints(bound.port()).into_iter()
            .filter(|ep| bound.is_ipv6() || ep.ip.parse::<Ipv4Addr>().is_ok()).collect()
    } else {
        vec![EndpointAddr { ip: bound.ip().to_string(), port: bound.port(),
            tier: connectivity::route_tier(bound.ip()), prefix_len: 0, interface_name: None,
            last_seen_ms: now_unix_ms() }]
    };
    DeviceProfile {
        device_id: identity.device_id(),
        device_name: config.device_name.clone(),
        platform: config.platform,
        os_version: config.os_version.clone(),
        app_version: config.app_version.clone(),
        ed25519_pub: identity.ed25519_public_bytes(),
        x25519_pub: identity.x25519_public_bytes(),
        iroh_node_id,
        endpoints,
        allowed_spaces,
    }
}

fn collect_clipboard_dir_entries(
    dir: &Path,
    rel_prefix: &str,
    out: &mut Vec<(String, PathBuf, bool)>,
) {
    out.push((rel_prefix.to_string(), dir.to_path_buf(), true));
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = read_dir.filter_map(|e| e.ok().map(|d| d.path())).collect();
    children.sort();
    for child in children {
        let Some(name_os) = child.file_name() else {
            continue;
        };
        let name = name_os.to_string_lossy();
        if name.is_empty() || name == "." || name == ".." {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&child) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let rel = format!("{rel_prefix}/{name}");
        if meta.is_dir() {
            collect_clipboard_dir_entries(&child, &rel, out);
        } else if meta.is_file() {
            out.push((rel, child, false));
        }
    }
}

#[cfg(test)]
#[tokio::test]
async fn expiring_an_otp_badge_keeps_the_copied_note() {
    let dir = tempfile::tempdir().unwrap();
    let engine = UniSyncEngine::start(transfer_recovery_tests::config(dir.path(), "OTP badges"))
        .await
        .unwrap();
    let text = "The office verification code is 4829. The delivery arrives tomorrow morning.";
    let record = engine
        .capture_local_text(text.into(), None, None, &ClipboardProbe::default())
        .await
        .unwrap()
        .unwrap();
    let badge_deadline = record.otp_info.unwrap().badge_expires_at_ms.unwrap();
    assert!(record.expires_at_ms.is_none());
    engine.expire_otp_badges(badge_deadline).unwrap();
    let saved = engine.storage.get_item(record.id).unwrap().unwrap();
    assert!(saved.otp_info.is_none());
    assert_eq!(saved.plain_text_preview().as_deref(), Some(text));
    engine.shutdown();
}

#[cfg(test)]
#[tokio::test]
async fn a_backup_waits_for_a_running_clean_up() {
    let dir = tempfile::tempdir().unwrap();
    let engine = UniSyncEngine::start(transfer_recovery_tests::config(dir.path(), "Backup"))
        .await
        .unwrap();
    let cleaning = engine.blob_lifecycle.write().await;
    let worker = engine.clone();
    let backup = tokio::task::spawn_blocking(move || worker.export_backup("synthetic passphrase"));
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(!backup.is_finished(), "the backup waits for the clean-up");
    drop(cleaning);
    assert!(!backup.await.unwrap().unwrap().is_empty());
    engine.shutdown();
}

#[cfg(test)]
#[tokio::test]
async fn a_requested_clean_up_waits_for_its_turn_or_says_it_did_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let engine = UniSyncEngine::start(transfer_recovery_tests::config(dir.path(), "Clean-up"))
        .await
        .unwrap();
    let clean_up = |patience| {
        let worker = engine.clone();
        tokio::task::spawn_blocking(move || worker.run_gc_within(patience))
    };
    let saving = engine.blob_lifecycle.read().await;
    let skipped = clean_up(std::time::Duration::from_millis(100)).await.unwrap();
    assert!(skipped.unwrap().is_none());
    let waiting = clean_up(std::time::Duration::from_secs(10));
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(!waiting.is_finished(), "the clean-up waits for the clip");
    assert!(engine.blob_lifecycle.try_read().is_ok(), "other clips can still be saved");
    drop(saving);
    assert!(waiting.await.unwrap().unwrap().is_some());
    engine.shutdown();
}

#[cfg(test)]
#[tokio::test]
async fn clear_unpinned_history_keeps_passive_otps_and_removes_badged_clips() {
    let dir = tempfile::tempdir().unwrap();
    let engine = UniSyncEngine::start(transfer_recovery_tests::config(dir.path(), "Clear codes"))
        .await
        .unwrap();
    let otp = engine
        .capture_otp(OtpCaptureInput {
            raw_text: "482910 is your Facebook code".into(),
            title: None,
            sender: None,
            app_id: None,
            app_name: None,
            channel: OtpChannel::Notification,
            received_at_ms: now_unix_ms(),
        })
        .await
        .unwrap()
        .unwrap();
    assert!(otp.expires_at_ms.is_some());
    let clip = engine
        .capture_local_text("482910".into(), None, None, &ClipboardProbe::default())
        .await
        .unwrap()
        .unwrap();
    assert_ne!(clip.id, otp.id);
    assert!(clip.expires_at_ms.is_none());
    let (_, count, token) = engine
        .storage
        .preview_clear_unpinned_local(&engine.get_spaces_state())
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(engine.clear_unpinned_local(&token).unwrap(), 1);
    let active = engine.list_active_otps().unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].id, otp.id);
    engine.shutdown();
}

#[cfg(test)]
mod transfer_recovery_tests {
    use super::*;
    use std::time::Duration;
    use tempfile::tempdir;
    use crate::transfer::stream_send_file;
    use unisync_protocol::TransferFileEntry;

    #[tokio::test]
    async fn startup_clipboard_guard_ignores_pin_order_and_uses_the_actual_copy_time() {
        let dir = tempdir().unwrap();
        let engine = UniSyncEngine::start(config(dir.path(), "Startup")).await.unwrap();
        let probe = ClipboardProbe::default();
        let first = engine.capture_local_text("First".into(), None, None, &probe).await.unwrap().unwrap();
        let last = engine.capture_local_text("Last".into(), None, None, &probe).await.unwrap().unwrap();
        engine.set_pinned(first.id, true).await.unwrap();
        assert_eq!(engine.storage.latest_local_clipboard_copy(engine.device_id()).unwrap(), Some(last.updated_hlc));
        let promoted = engine.promote_item(first.id).await.unwrap().unwrap();
        assert_eq!(engine.storage.latest_local_clipboard_copy(engine.device_id()).unwrap(), Some(promoted.updated_hlc));
        engine.shutdown();
    }

    #[tokio::test]
    async fn restart_remembers_a_local_recopy_of_another_devices_clip() {
        let source_dir = tempdir().unwrap();
        let dest_dir = tempdir().unwrap();
        let sender = UniSyncEngine::start(config(source_dir.path(), "Sender")).await.unwrap();
        let receiver = UniSyncEngine::start(config(dest_dir.path(), "Receiver")).await.unwrap();
        pair(&sender, &receiver).await;
        let probe = ClipboardProbe::default();
        let incoming = sender.capture_local_text("Remote note".into(), None, None, &probe).await.unwrap().unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while receiver.storage.visible_item(incoming.id).unwrap().is_none() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.unwrap();
        let local = receiver.capture_local_text("Local note".into(), None, None, &probe).await.unwrap().unwrap();
        receiver.set_pinned(incoming.id, true).await.unwrap();
        assert_eq!(receiver.storage.latest_local_clipboard_copy(receiver.device_id()).unwrap(), Some(local.updated_hlc));
        let copied = receiver.promote_item(incoming.id).await.unwrap().unwrap();
        assert_eq!(copied.origin_device_id, sender.device_id());
        assert_eq!(copied.updated_hlc.node_id, receiver.device_id());
        receiver.shutdown();
        sender.shutdown();
        drop(receiver);
        let restarted = UniSyncEngine::start(config(dest_dir.path(), "Receiver")).await.unwrap();
        assert_eq!(restarted.storage.latest_local_clipboard_copy(restarted.device_id()).unwrap(), Some(copied.updated_hlc));
        restarted.shutdown();
    }

    #[tokio::test]
    async fn replacing_clipboard_image_can_reclaim_unprotected_previous_image() {
        let dir = tempdir().unwrap();
        let mut cfg = config(dir.path(), "image replacement");
        cfg.max_storage_bytes = 100 * 1024;
        let engine = UniSyncEngine::start(cfg).await.unwrap();
        let probe = ClipboardProbe::default();
        let capture = |byte| {
            engine.capture_local_image(
                vec![byte; 60 * 1024], "image/png".into(), None, None, None, &probe,
            )
        };
        let previous = capture(1).await.unwrap().unwrap();

        let read = engine.storage.protect_clipboard_read(ClipboardReadTarget::Item(previous.id));
        let blocked = capture(2).await.unwrap_err();
        assert!(blocked.to_string().contains("storage is full"));
        assert!(engine.storage.get_item(previous.id).unwrap().is_some());
        drop(read);

        let reading_previous = engine.storage.protect_clipboard_read(ClipboardReadTarget::Blob(previous.content_hash));
        assert!(capture(2).await.unwrap_err().to_string().contains("storage is full"));
        assert!(engine.storage.get_item(previous.id).unwrap().is_some());
        drop(reading_previous);
        let manual = engine.capture_manual_image(
            vec![2; 60 * 1024], "image/png".into(), None, None, None, &probe,
        ).await.unwrap_err();
        assert!(manual.to_string().contains("storage is full"));
        let screenshot = engine.capture_screenshot(vec![2; 60 * 1024], "image/png".into(), false).await;
        assert!(screenshot.unwrap_err().to_string().contains("storage is full"));
        let team = ClipboardProbe { team_only: true, ..Default::default() };
        let staged = engine.capture_manual_image(
            vec![2; 60 * 1024], "image/png".into(), None, None, None, &team,
        ).await;
        assert!(staged.unwrap_err().to_string().contains("storage is full"));
        let _unrelated = engine.storage.protect_clipboard_read(ClipboardReadTarget::Blob([7; 32]));
        let current = capture(2).await.unwrap().unwrap();
        assert!(engine.storage.get_item(previous.id).unwrap().is_none());
        assert!(engine.storage.get_item(current.id).unwrap().is_some());
        engine.set_pinned(current.id, true).await.unwrap();
        assert!(capture(3).await.unwrap_err().to_string().contains("storage is full"));
        engine.set_pinned(current.id, false).await.unwrap();
        engine.set_tags(current.id, vec!["keep".into()]).await.unwrap();
        assert!(capture(3).await.unwrap_err().to_string().contains("storage is full"));
        engine.set_tags(current.id, vec![]).await.unwrap();
        engine.keep_clipboard_item_offline(current.id).await.unwrap();
        assert!(capture(3).await.unwrap_err().to_string().contains("storage is full"));
        assert!(engine.storage.get_item(current.id).unwrap().is_some());
        engine.shutdown();
    }

    #[tokio::test]
    async fn failed_image_replacement_rolls_back_eviction() {
        let dir = tempdir().unwrap();
        let mut cfg = config(dir.path(), "failed image replacement");
        cfg.max_storage_bytes = 100 * 1024;
        let engine = UniSyncEngine::start(cfg).await.unwrap();
        let probe = ClipboardProbe::default();
        let capture = |byte| {
            engine.capture_local_image(
                vec![byte; 60 * 1024], "image/png".into(), None, None, None, &probe,
            )
        };
        let previous = capture(1).await.unwrap().unwrap();
        engine.storage.with_conn(|conn| {
            conn.execute_batch(
                "CREATE TEMP TRIGGER reject_clipboard_image BEFORE INSERT ON paste_items
                 BEGIN SELECT RAISE(ABORT, 'synthetic clipboard insert failure'); END;",
            )?;
            Ok(())
        }).unwrap();

        let error = capture(2).await.unwrap_err();
        assert!(error.to_string().contains("synthetic clipboard insert failure"));
        let saved = engine.storage.get_item(previous.id).unwrap().unwrap();
        assert_eq!(
            engine.load_representation_bytes(saved.id, &saved.representations[0], None)
                .await.unwrap(),
            vec![1; 60 * 1024],
        );
        engine.shutdown();
    }

    #[test]
    fn active_partial_is_reserved_while_another_attachment_prepares() {
        let dir = tempdir().unwrap();
        let active = format!("{}-{}.part", Uuid::new_v4(), "a".repeat(64));
        let other = format!("{}-{}.part", Uuid::new_v4(), "b".repeat(64));
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        let resumes = AttachmentResumes::from([(active.clone(), (Arc::downgrade(&lock), 8))]);
        std::fs::write(dir.path().join(&active), [1, 2]).unwrap();
        assert!(prepare_clipboard_partial(dir.path(), &other, 4, 10, &resumes).unwrap().is_none());
        assert!(dir.path().join(&active).exists());
        assert!(prepare_clipboard_partial(dir.path(), &other, 2, 10, &resumes).unwrap().is_some());
    }

    #[test]
    fn completed_partial_can_disappear_after_directory_listing() {
        let dir = tempdir().unwrap();
        let partials = dir.path().join("partials");
        std::fs::create_dir(&partials).unwrap();
        let bytes = b"first attachment";
        let hash = blake3::hash(bytes);
        let name = format!("{}-{}.part", Uuid::new_v4(), hash.to_hex());
        let partial = partials.join(&name);
        let dest = dir.path().join("first");
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        let resumes = AttachmentResumes::from([(
            name,
            (Arc::downgrade(&lock), bytes.len() as u64),
        )]);
        let mut assembler = FileChunkAssembler::resume(
            *hash.as_bytes(),
            bytes.len() as u64,
            dest.clone(),
            partial.clone(),
        ).unwrap();
        assembler.push_chunk(0, bytes).unwrap();
        let listed = std::fs::read_dir(&partials).unwrap().next().unwrap().unwrap();
        assert_eq!(listed.path(), partial);
        let sized_path = listed.path();
        assert_eq!(std::fs::symlink_metadata(&sized_path).unwrap().len(), bytes.len() as u64);

        assembler.finalize_and_verify().unwrap();
        drop(lock);
        assert_eq!(
            std::fs::symlink_metadata(&partial).unwrap_err().kind(),
            std::io::ErrorKind::NotFound,
        );
        assert!(reclaim_clipboard_partials([Ok(listed)], "next.part", 8, 8, &resumes).unwrap());
        remove_clipboard_partial(&sized_path).unwrap();
        assert_eq!(std::fs::read(dest).unwrap(), bytes);
    }

    #[test]
    #[cfg(windows)]
    fn clipboard_names_are_sanitized_only_when_materialized() {
        let relative = "AUX/Report: final?.pdf";
        assert!(unisync_protocol::validate_clipboard_relative_path(relative).is_ok());
        let path = join_relative_path(Path::new("staging"), relative);
        assert!(path.starts_with("staging"));
        assert_eq!(path.extension().and_then(|ext| ext.to_str()), Some("pdf"));
        assert!(path.components().all(|component| {
            unisync_protocol::valid_windows_file_name(component.as_os_str().to_str().unwrap())
        }));
        assert_ne!(path.file_name(), Some(std::ffi::OsStr::new("Report: final?.pdf")));
    }

    pub(super) fn config(root: &Path, name: &str) -> EngineConfig {
        let mut cfg =
            EngineConfig::default_for(root.to_owned(), name.to_string(), PlatformKind::MacOs);
        cfg.bind_addr = "127.0.0.1:0".parse().unwrap();
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        cfg.local_ref_threshold_bytes = 32;
        cfg.download_dir = root.join("downloads");
        cfg.auto_accept_file_transfers = false;
        cfg
    }

    pub(super) async fn pair(a: &Arc<UniSyncEngine>, b: &Arc<UniSyncEngine>) {
        let pin = a
            .start_pairing_acceptor(PairingMode::Pin6, 120)
            .unwrap()
            .pin6
            .unwrap();
        b.pair_with_pin(a.local_quic_addr(), &pin).await.unwrap();
    }

    #[tokio::test]
    async fn stalled_peer_does_not_hold_up_the_next_clipboard_capture() {
        let a = tempdir().unwrap();
        let b = tempdir().unwrap();
        let sender = UniSyncEngine::start(config(a.path(), "Sender")).await.unwrap();
        let address = sender.local_quic_addr();
        let pin = sender.start_pairing_acceptor(PairingMode::Pin6, 120).unwrap().pin6.unwrap();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let (pause_tx, pause_rx) = tokio::sync::oneshot::channel();
        let (paused_tx, paused_rx) = tokio::sync::oneshot::channel();
        let (resume, gate) = std::sync::mpsc::channel::<Vec<Uuid>>();
        let peer = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                let receiver = UniSyncEngine::start(config(b.path(), "Receiver")).await.unwrap();
                receiver.pair_with_pin(address, &pin).await.unwrap();
                ready_tx.send(receiver.device_id()).unwrap();
                if pause_rx.await.is_err() { return; }
                // Hold this peer's event loop still without closing its open connection.
                paused_tx.send(()).unwrap();
                if let Ok(ids) = gate.recv_timeout(Duration::from_secs(5)) {
                    tokio::time::timeout(Duration::from_secs(15), async {
                        while !ids.iter().all(|id| receiver.storage.visible_item(*id).unwrap().is_some()) {
                            tokio::time::sleep(Duration::from_millis(20)).await;
                        }
                    }).await.expect("all five captures must reach the resumed peer");
                }
                receiver.shutdown();
            })
        });
        let receiver = ready_rx.await.unwrap();
        tokio::time::timeout(Duration::from_secs(15), async {
            while !sender.connected_peers().await.iter().any(|(id, _)| *id == receiver) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.expect("establish the live link before stalling it");
        pause_tx.send(()).unwrap();
        paused_rx.await.unwrap();
        let result = tokio::time::timeout(Duration::from_secs(1), async {
            let mut ids = Vec::new();
            for n in 0..5 {
                let item = sender.capture_local_text(format!("Copy {n}"), None, None, &ClipboardProbe::default())
                    .await.unwrap().unwrap();
                assert!(sender.storage.visible_item(item.id).unwrap().is_some());
                ids.push(item.id);
            }
            ids
        }).await.expect("waiting for a peer delayed the next copy");
        resume.send(result).unwrap();
        tokio::task::spawn_blocking(move || peer.join().unwrap()).await.unwrap();
        sender.shutdown();
    }

    #[tokio::test]
    async fn preparing_a_team_share_keeps_text_images_and_files_off_the_personal_circle() {
        let dir = tempdir().unwrap();
        let personal_dir = tempdir().unwrap();
        let mut cfg = config(dir.path(), "Phone");
        cfg.platform = PlatformKind::Android;
        let phone = UniSyncEngine::start(cfg).await.unwrap();
        let personal = UniSyncEngine::start(config(personal_dir.path(), "Personal")).await.unwrap();
        pair(&phone, &personal).await;
        let probe = ClipboardProbe {
            platform: Some(PlatformKind::Android),
            source_app_name: Some("Android Share".into()),
            team_only: true,
            ..Default::default()
        };
        let path = dir.path().join("fixture.txt");
        std::fs::write(&path, b"private attachment").unwrap();
        let mut records = Vec::new();
        for _ in 0..2 {
            records.push(phone.capture_manual_image(b"Image".to_vec(), "image/png".into(), None, None, None, &probe)
                .await.unwrap().expect("repeat image share must open Team review"));
        }
        let screenshot = || phone.capture_screenshot(b"Image".to_vec(), "image/png".into(), false);
        let private = screenshot().await.unwrap().expect("a Team review is not a clipboard capture");
        assert!(records.iter().all(|staged| staged.id != private.id));
        assert!(screenshot().await.unwrap().is_none());
        for _ in 0..2 {
            records.push(phone.capture_manual_files(vec![path.clone()], &probe)
                .await.unwrap().expect("repeat file share must open Team review"));
        }
        for _ in 0..2 {
            records.push(phone.capture_manual_text("Private".into(), Some("<b>Private</b>".into()), None, &probe)
                .await.unwrap().expect("repeat rich text share must open Team review"));
        }
        assert_eq!(records.iter().map(|r| r.id).collect::<HashSet<_>>().len(), 6);
        let ignored = ClipboardProbe { android_is_sensitive: true, ..probe.clone() };
        assert!(phone.capture_manual_text("Excluded".into(), None, None, &ignored).await.unwrap().is_none());
        for record in records {
            assert!(phone.storage.visible_item(record.id).unwrap().is_some());
            assert!(phone.check_clip_file_access(personal.device_id(), true, &[record.id]).is_err());
            assert!(phone.set_tags(record.id, vec!["team".into()]).await.unwrap());
            assert_eq!(phone.storage.item_replication_scope(record.id).unwrap(), None);
            assert!(phone.sync_clip_to_peer(record.id, personal.device_id()).await.is_err());
            assert!(personal.storage.visible_item(record.id).unwrap().is_none());
        }
        assert_eq!(phone.storage.latest_local_clipboard_copy(phone.device_id()).unwrap(), Some(private.updated_hlc));
        assert!(screenshot().await.unwrap().is_none(), "Team staging must not reset screenshot deduplication");
        personal.shutdown();
        phone.shutdown();
    }

    #[tokio::test]
    async fn screenshot_sharing_is_per_capture_and_private_images_do_not_replay() {
        let phone_dir = tempdir().unwrap();
        let mac_dir = tempdir().unwrap();
        let mut cfg = config(phone_dir.path(), "Phone");
        cfg.platform = PlatformKind::Android;
        let phone = UniSyncEngine::start(cfg).await.unwrap();
        let mac = UniSyncEngine::start(config(mac_dir.path(), "Mac")).await.unwrap();
        pair(&phone, &mac).await;
        let shot = |bytes: &[u8], share| phone.capture_screenshot(bytes.to_vec(), "image/png".into(), share);
        let private = shot(b"private", false).await.unwrap().unwrap();
        assert!(phone.storage.visible_item(private.id).unwrap().is_some());
        assert_eq!(phone.storage.item_replication_scope(private.id).unwrap(), None);
        let shared = shot(b"shared", true).await.unwrap().unwrap();
        assert_eq!(phone.storage.item_replication_scope(shared.id).unwrap(), Some(SharingScope::Circle));
        assert!(shot(b"shared", true).await.unwrap().is_none());
        let received = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(record) = mac.storage.get_item(shared.id).unwrap() {
                    break record;
                }
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
        }).await.unwrap();
        assert_eq!(received.primary_type, PasteType::Image);
        assert_eq!(mac.load_representation_bytes(received.id, &received.representations[0],
            Some(phone.device_id())).await.unwrap(), b"shared");
        assert!(mac.storage.get_item(private.id).unwrap().is_none());
        let local_again = shot(b"shared", false).await.unwrap().unwrap();
        assert_ne!(local_again.id, shared.id);
        assert_eq!(phone.storage.item_replication_scope(local_again.id).unwrap(), None);
        phone.update_privacy_config(PrivacyPolicyConfig::default());
        assert!(shot(b"paused", true).await.unwrap().is_none());
        mac.shutdown();
        phone.shutdown();
    }

    #[tokio::test]
    async fn screenshot_revision_is_atomic_and_preserves_deliberately_kept_frames() {
        let dir = tempdir().unwrap();
        let mut cfg = config(dir.path(), "Phone");
        cfg.platform = PlatformKind::Android;
        cfg.max_storage_bytes = 64;
        let phone = UniSyncEngine::start(cfg).await.unwrap();
        let frame = |value, size, previous| {
            phone.capture_screenshot_revision(
                vec![value; size], "image/png".into(), false, None, previous, || Ok(None),
            )
        };
        let first = frame(1, 32, None).await.unwrap().unwrap();
        assert!(frame(2, 65, Some(first.id)).await.is_err());
        let visible = |id| phone.storage.visible_item(id).unwrap().is_some();
        assert!(visible(first.id), "failed revision removed the initial frame");
        let second = frame(2, 60, Some(first.id)).await.unwrap().unwrap();
        assert!(!visible(first.id) && visible(second.id));
        let third = frame(3, 64, Some(second.id)).await.unwrap().unwrap();
        assert!(!visible(second.id) && visible(third.id));
        assert_eq!(phone.search(&SearchFilter::default()).unwrap().len(), 1);

        phone.set_retention_policy(86_400_000, 1024);
        phone.set_pinned(third.id, true).await.unwrap();
        let fourth = frame(4, 66, Some(third.id)).await.unwrap().unwrap();
        assert!(visible(third.id) && visible(fourth.id));
        phone.promote_item(fourth.id).await.unwrap().unwrap();
        let fifth = frame(5, 70, Some(fourth.id)).await.unwrap().unwrap();
        assert!(visible(fourth.id) && visible(fifth.id));
        assert!(phone.storage.set_clipboard_description(
            fifth.id, fifth.content_hash, Some("saved frame"),
        ).unwrap());
        let sixth = frame(6, 72, Some(fifth.id)).await.unwrap().unwrap();
        assert!(visible(fifth.id) && visible(sixth.id));
        let preparing = phone.storage.protect_clipboard_read(ClipboardReadTarget::Sharing(sixth.id));
        let latest = frame(7, 74, Some(sixth.id)).await.unwrap().unwrap();
        drop(preparing);
        assert!(visible(sixth.id) && visible(latest.id));
        phone.shutdown();
    }

    #[tokio::test]
    async fn late_scrolling_screenshot_replicates_as_history_at_its_original_time() {
        let phone_dir = tempdir().unwrap();
        let mac_dir = tempdir().unwrap();
        let mut cfg = config(phone_dir.path(), "Phone");
        cfg.platform = PlatformKind::Android;
        let phone = UniSyncEngine::start(cfg).await.unwrap();
        let mac = UniSyncEngine::start(config(mac_dir.path(), "Laptop")).await.unwrap();
        pair(&phone, &mac).await;
        let captured_at = now_unix_ms().saturating_sub(70_000);
        let initial = phone.capture_screenshot_with_preview(
            b"first frame".to_vec(), "image/png".into(), true, None, || Ok(Some(captured_at)),
        ).await.unwrap().unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while mac.storage.visible_item(initial.id).unwrap().is_none() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        }).await.unwrap();
        let mut events = mac.subscribe();
        let current = phone.capture_screenshot(b"newer".to_vec(), "image/png".into(), true)
            .await.unwrap().unwrap();
        let late = phone.capture_screenshot_revision(
            b"stitched".to_vec(), "image/png".into(), true, None, Some(initial.id), || Ok(Some(captured_at)),
        ).await.unwrap().unwrap();
        assert!(phone.storage.visible_item(initial.id).unwrap().is_none());
        assert!(current.last_copied_hlc() > late.last_copied_hlc());
        assert_eq!(late.last_copied_hlc().physical_ms, captured_at);
        assert!(late.updated_hlc > current.updated_hlc);
        tokio::time::timeout(Duration::from_secs(15), async {
            let (mut live, mut history) = (false, false);
            while !live || !history {
                match events.recv().await.unwrap() {
                    EngineEvent::RemotePasteReceived(r) => {
                        assert_ne!(r.id, late.id, "a late import must not replace a newer clipboard");
                        live |= r.id == current.id;
                    }
                    EngineEvent::RemoteHistoryUpdated(r) if r.id == late.id => {
                        assert_eq!(r.last_copied_hlc().physical_ms, captured_at);
                        history = true;
                    }
                    _ => {}
                }
            }
            while mac.storage.visible_item(initial.id).unwrap().is_some() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        }).await.unwrap();
        mac.shutdown();
        phone.shutdown();
    }

    #[tokio::test]
    async fn explicit_screenshot_share_delivers_only_to_the_chosen_authorized_mac() {
        use unisync_protocol::SpaceId;

        let phone_dir = tempdir().unwrap();
        let mac_dir = tempdir().unwrap();
        let other_dir = tempdir().unwrap();
        let mut cfg = config(phone_dir.path(), "Phone");
        cfg.platform = PlatformKind::Android;
        let phone = UniSyncEngine::start(cfg).await.unwrap();
        let mac = UniSyncEngine::start(config(mac_dir.path(), "Laptop")).await.unwrap();
        let other = UniSyncEngine::start(config(other_dir.path(), "Other")).await.unwrap();
        pair(&phone, &mac).await;
        pair(&phone, &other).await;
        let peer = mac.device_id();
        let bytes = b"synthetic full scrolling screenshot";
        let item = phone.capture_screenshot(bytes.to_vec(), "image/png".into(), false)
            .await.unwrap().unwrap();
        let file = phone_dir.path().join("full.png");
        std::fs::write(&file, bytes).unwrap();
        let offer = || phone.send_clip_files_to_peer(peer, vec![file.clone()], None, vec![item.id]);
        phone.set_device_space_role(peer, DeviceSpaceRole::Personal).await.unwrap();
        phone.storage.set_item_space(item.id, SpaceId::Work, false).unwrap();
        assert!(offer().await.is_err());
        assert!(mac.list_transfers().is_empty());
        assert!(phone.list_transfers().is_empty());

        phone.storage.set_item_space(item.id, SpaceId::Personal, false).unwrap();
        let unrelated = phone_dir.path().join("unrelated.png");
        std::fs::write(&unrelated, vec![0; bytes.len()]).unwrap();
        assert!(phone.send_clip_files_to_peer(peer, vec![unrelated], None, vec![item.id])
            .await.is_err());
        assert!(phone.send_clip_files_to_peer(peer, vec![file.clone(), file.clone()], None, vec![item.id])
            .await.is_err());
        let missing = phone_dir.path().join("missing.png");
        assert!(phone.send_clip_files_to_peer(peer, vec![file.clone(), missing], None, vec![item.id])
            .await.is_err());
        assert!(mac.list_transfers().is_empty());
        let id = offer().await.unwrap().transfer_id;
        assert_eq!(phone.transfers.source_items(id).unwrap(), vec![item.id]);
        tokio::time::timeout(Duration::from_secs(15), async {
            while mac.get_transfer(id).is_none() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            mac.accept_transfer(id, None).await.unwrap();
            while phone.get_transfer(id).unwrap().status != TransferStatus::Completed {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.unwrap();
        let received = mac.get_transfer(id).unwrap();
        assert_eq!(received.status, TransferStatus::Completed);
        assert_eq!(received.saved_paths.len(), 1);
        assert_eq!(std::fs::read(&received.saved_paths[0]).unwrap(), bytes);
        assert!(mac.storage.get_item(item.id).unwrap().is_none());
        assert!(other.storage.get_item(item.id).unwrap().is_none());
        assert!(other.list_transfers().is_empty());

        // Losing access between offer and acceptance withdraws the transfer on both peers.
        let withdrawn = offer().await.unwrap().transfer_id;
        phone.storage.set_item_space(item.id, SpaceId::Work, false).unwrap();
        mac.accept_transfer(withdrawn, None).await.unwrap();
        tokio::time::timeout(Duration::from_secs(15), async {
            while mac.get_transfer(withdrawn).unwrap().status != TransferStatus::Cancelled {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.unwrap();
        assert_eq!(phone.get_transfer(withdrawn).unwrap().status, TransferStatus::Cancelled);
        assert!(mac.get_transfer(withdrawn).unwrap().saved_paths.is_empty());
        assert!(!phone.transfers.needs_outgoing_sources(withdrawn));
        other.shutdown();
        mac.shutdown();
        phone.shutdown();
    }

    #[tokio::test]
    async fn interrupted_prefix_and_lost_decision_and_ack() {
        let src = tempdir().unwrap();
        let dst = tempdir().unwrap();
        let a = UniSyncEngine::start(config(src.path(), "sender"))
            .await
            .unwrap();
        let b = UniSyncEngine::start(config(dst.path(), "receiver"))
            .await
            .unwrap();
        pair(&a, &b).await;
        let peer = b.device_id();
        let id = Uuid::now_v7();
        let entry = TransferFileEntry {
            file_index: 0,
            relative_path: "file".into(),
            size_bytes: 6,
            is_dir: false,
            unix_mode: None,
            mime_type: None,
        };
        let offer = WireMessage::FileTransferOffer {
            transfer_id: id,
            sender_device_id: a.device_id(),
            sender_device_name: "sender".into(),
            entries: vec![entry],
            total_bytes: 6,
            note: None,
            created_at_ms: 1,
        };
        b.handle_trusted_message(a.device_id(), offer).await;
        // No outgoing observer is registered, so the initial decision is lost.
        b.accept_transfer(id, None).await.unwrap();
        assert!(matches!(
            a.query_transfer(peer, id, None).await.unwrap(),
            WireMessage::FileTransferResponse { accepted: true, .. }
        ));
        let link = a.transfer_link(peer).await.unwrap();
        let (mut send, mut recv) = a.open_bi_on_link(&link).await.unwrap();
        send.write_wire(&WireMessage::FileTransferStreamOpen {
            transfer_id: id,
            file_index: 0,
            start_offset: 0,
            expected_remaining_bytes: 6,
            wait_for_resume_ready: false,
        })
        .await
        .unwrap();
        send.write_all(&3u32.to_be_bytes()).await.unwrap();
        send.write_all(b"abc").await.unwrap();
        send.finish().await;
        assert!(matches!(
            recv.read_wire().await.unwrap(),
            Some(WireMessage::FileTransferAck { ok: false, .. })
        ));
        link.quic.as_ref().unwrap().close(0u32.into(), b"interrupted transfer");
        let replacement = tokio::time::timeout(std::time::Duration::from_secs(15), async {
            loop {
                if let Ok(next) = a.transfer_link(peer).await {
                    if next.session != link.session && !next.is_closed() {
                        return next;
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
        assert_ne!(replacement.session, link.session);
        assert!(matches!(
            a.query_transfer(peer, id, Some(0)).await.unwrap(),
            WireMessage::FileTransferCheckpoint {
                offset: 3,
                completed: false,
                ..
            }
        ));
        let path = src.path().join("file");
        std::fs::write(&path, b"abcdef").unwrap();
        let send_remaining = |offset| {
            let path = path.clone();
            let a = a.clone();
            async move {
                let link = a.transfer_link(peer).await.unwrap();
                let (mut send, mut recv) = a.open_bi_on_link(&link).await.unwrap();
                stream_send_file(
                    &mut send,
                    &mut recv,
                    id,
                    0,
                    &path,
                    offset,
                    &Default::default(),
                    |_| {},
                )
                .await
            }
        };
        // A valid suffix cannot conceal a damaged local prefix.
        std::fs::write(b.transfers.partial_path(id, 0).unwrap(), b"xxx").unwrap();
        assert!(send_remaining(3).await.unwrap_err().contains("integrity"));
        assert!(!dst.path().join("downloads/file").exists());
        std::fs::write(b.transfers.partial_path(id, 0).unwrap(), b"abc").unwrap();
        let mut snapshot = b.get_transfer(id).unwrap();
        snapshot.direction = TransferDirection::Outgoing;
        snapshot.peer_device_id = peer;
        snapshot.status = TransferStatus::Offered;
        let entries = snapshot.entries.clone();
        let (tx, rx) = oneshot::channel();
        let (flag, notify) = a
            .transfers
            .insert_outgoing(snapshot, HashMap::from([(0, path)]), tx)
            .unwrap();
        // Trigger the worker's real retry loop with an obsolete offset. The receiver
        // reports the durable prefix, and the worker hashes it before resuming.
        a.transfers.deliver_offer_response(
            id,
            OfferDecision {
                accepted: true,
                reason: None,
                resume_offsets: vec![unisync_protocol::TransferResumeOffset {
                    file_index: 0,
                    byte_offset: 1,
                }],
            },
        );
        tokio::time::timeout(
            std::time::Duration::from_secs(15),
            a.run_outgoing_transfer_worker(id, peer, entries, flag, notify, rx, false),
        )
        .await
        .unwrap();
        assert_eq!(
            a.get_transfer(id).unwrap().status,
            TransferStatus::Completed
        );
        // The sender can recover a lost final ACK without replaying a completed file.
        assert!(matches!(
            a.query_transfer(peer, id, Some(0)).await.unwrap(),
            WireMessage::FileTransferCheckpoint {
                offset: 6,
                completed: true,
                ..
            }
        ));
        assert_eq!(
            std::fs::read(dst.path().join("downloads/file")).unwrap(),
            b"abcdef"
        );
        assert_eq!(b.get_transfer(id).unwrap().completed_files, 1);
        let next = Uuid::now_v7();
        let mut incoming = b.get_transfer(id).unwrap();
        incoming.transfer_id = next;
        incoming.entries[0].relative_path = "second".into();
        incoming.status = TransferStatus::Offered;
        incoming.completed_files = 0;
        incoming.saved_paths.clear();
        b.transfers.insert_incoming(incoming.clone()).unwrap();
        b.accept_transfer(next, None).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        incoming.direction = TransferDirection::Outgoing;
        incoming.peer_device_id = peer;
        let entries = incoming.entries.clone();
        let (tx, rx) = oneshot::channel();
        let (flag, notify) = a
            .transfers
            .insert_outgoing(incoming, HashMap::from([(0, src.path().join("file"))]), tx)
            .unwrap();
        tokio::time::timeout(
            std::time::Duration::from_secs(12),
            a.run_outgoing_transfer_worker(next, peer, entries, flag, notify, rx, false),
        )
        .await
        .unwrap();
        assert_eq!(
            a.get_transfer(next).unwrap().status,
            TransferStatus::Completed
        );
        assert_eq!(
            std::fs::read(dst.path().join("downloads/second")).unwrap(),
            b"abcdef"
        );
    }

    #[tokio::test]
    async fn stage_complete_bundle_and_reject_changed_reference() {
        let src = tempdir().unwrap();
        let dst = tempdir().unwrap();
        let a = UniSyncEngine::start(config(src.path(), "origin"))
            .await
            .unwrap();
        let b = UniSyncEngine::start(config(dst.path(), "recipient"))
            .await
            .unwrap();
        pair(&a, &b).await;
        let dir = src.path().join("bundle");
        std::fs::create_dir_all(dir.join("nested/empty")).unwrap();
        let standalone = src.path().join("outside");
        std::fs::write(&standalone, [3; 90]).unwrap();
        std::fs::write(dir.join("first"), [1; 64]).unwrap();
        std::fs::write(dir.join("nested/second"), [2; 80]).unwrap();
        let missing_peer = DeviceId::from_ed25519_pub(&[7; 32]);
        let outcomes = a
            .send_files_with_results(
                vec![missing_peer, b.device_id()],
                vec![standalone.clone()],
                None,
            )
            .await;
        assert_eq!(outcomes[0].0, missing_peer);
        assert!(outcomes[0].1.is_err());
        assert_eq!(outcomes[1].0, b.device_id());
        assert!(outcomes[1].1.is_ok());
        let record = a
            .capture_local_files(vec![dir.clone(), standalone], &Default::default())
            .await
            .unwrap()
            .unwrap();
        b.storage
            .insert_or_merge_paste(&record, &[], false)
            .unwrap();
        let roots = b
            .stage_file_bundle(&record, &dst.path().join("stage"))
            .await
            .unwrap();
        assert_eq!(roots.len(), 2);
        assert!(roots[0].join("nested/empty").is_dir());
        assert_eq!(std::fs::read(roots[0].join("first")).unwrap(), [1; 64]);
        assert_eq!(
            std::fs::read(roots[0].join("nested/second")).unwrap(),
            [2; 80]
        );
        assert_eq!(std::fs::read(&roots[1]).unwrap(), [3; 90]);
        let mut wrong = [1; 64];
        wrong[0] = 9;
        std::fs::write(dir.join("first"), wrong).unwrap();
        let hash = *blake3::hash(&[1; 64]).as_bytes();
        assert!(a
            .blob_store
            .read_chunk(&hash, Some(&dir.join("first")), 0, 64)
            .is_err());
        // A verified recipient now supplies the original bytes.
        let out = src.path().join("recovered");
        a.pull_remote_blob_to_path(record.id, hash, 64, Some(b.device_id()), &out)
            .await
            .unwrap();
        assert_eq!(std::fs::read(out).unwrap(), [1; 64]);
        assert!(a
            .pull_remote_blob(record.id, hash, u64::MAX, None)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn parallel_monitor_and_manual_file_capture_deduplicate_without_duplicate_transport() {
        let win_dir = tempdir().unwrap();
        let mac_dir = tempdir().unwrap();
        let win = UniSyncEngine::start(config(win_dir.path(), "WinPC"))
            .await
            .unwrap();
        let mac = UniSyncEngine::start(config(mac_dir.path(), "MacBook"))
            .await
            .unwrap();
        let mut mac_events = mac.subscribe();
        pair(&win, &mac).await;
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while win.connected_peers().await.is_empty() || mac.connected_peers().await.is_empty() {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("win and mac should establish live peer links");

        let readme = win_dir.path().join("README.md");
        std::fs::write(&readme, b"# UniSync Synthetic README\n").unwrap();

        let explorer_probe = ClipboardProbe {
            platform: Some(PlatformKind::Windows),
            source_app_id: Some("explorer".into()),
            source_app_name: Some("explorer".into()),
            ..Default::default()
        };
        let manual_probe = ClipboardProbe {
            platform: Some(PlatformKind::Windows),
            source_app_id: None,
            source_app_name: None,
            ..Default::default()
        };

        // Simulate concurrent monitor + manual capture + duplicate path list
        let (r1, r2, r3) = tokio::join!(
            win.capture_local_files(vec![readme.clone(), readme.clone()], &explorer_probe),
            win.capture_local_files(vec![readme.clone()], &manual_probe),
            win.capture_local_files(vec![readme.clone()], &explorer_probe),
        );
        let captured: Vec<_> = [r1.unwrap(), r2.unwrap(), r3.unwrap()]
            .into_iter()
            .flatten()
            .collect();
        assert_eq!(
            captured.len(),
            1,
            "parallel monitor/manual captures must commit exactly once"
        );
        let first_id = captured[0].id;

        // Follow-up Explorer OLE flush burst 50ms later must also be suppressed
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(win
            .capture_local_files(vec![readme.clone()], &explorer_probe)
            .await
            .unwrap()
            .is_none());
        assert_eq!(win.storage.all_visible_items().unwrap().len(), 1);

        // Peer receives exactly ONE live RemotePasteReceived for README.md
        let received = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                match mac_events.recv().await {
                    Ok(EngineEvent::RemotePasteReceived(rec)) if rec.id == first_id => return rec,
                    _ => continue,
                }
            }
        })
        .await
        .expect("mac should receive README.md live once");
        assert_eq!(received.primary_type, PasteType::File);

        let second_live = tokio::time::timeout(std::time::Duration::from_millis(400), async {
            loop {
                match mac_events.recv().await {
                    Ok(EngineEvent::RemotePasteReceived(rec)) => return rec,
                    _ => continue,
                }
            }
        })
        .await;
        assert!(
            second_live.is_err(),
            "peer must not receive a duplicate live file arrival"
        );
        assert_eq!(mac.storage.all_visible_items().unwrap().len(), 1);

        win.shutdown();
        mac.shutdown();
    }

    #[tokio::test]
    async fn recapture_of_materialized_remote_file_is_suppressed_while_intentional_recopy_works() {
        let mac_dir = tempdir().unwrap();
        let win_dir = tempdir().unwrap();
        let mac = UniSyncEngine::start(config(mac_dir.path(), "MacBook"))
            .await
            .unwrap();
        let win = UniSyncEngine::start(config(win_dir.path(), "WinPC"))
            .await
            .unwrap();
        let mut mac_events = mac.subscribe();
        let mut win_events = win.subscribe();
        pair(&mac, &win).await;
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while mac.connected_peers().await.is_empty() || win.connected_peers().await.is_empty() {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("mac and win should establish live peer links");

        let mac_readme = mac_dir.path().join("README.md");
        let payload = b"# Synthetic cross-device README\n";
        std::fs::write(&mac_readme, payload).unwrap();

        let original = mac
            .capture_local_files(
                vec![mac_readme.clone()],
                &ClipboardProbe {
                    platform: Some(PlatformKind::MacOs),
                    source_app_name: Some("Finder".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap()
            .expect("mac captures README.md");

        let remote_on_win = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                match win_events.recv().await {
                    Ok(EngineEvent::RemotePasteReceived(rec)) if rec.id == original.id => {
                        return rec;
                    }
                    _ => continue,
                }
            }
        })
        .await
        .expect("win receives README.md live");

        // Materialize remote file into Windows staging directory
        let staged_root = win_dir.path().join("staging").join(remote_on_win.id.to_string());
        let staged_paths = win
            .stage_file_bundle(&remote_on_win, &staged_root)
            .await
            .expect("stage remote README.md");
        assert_eq!(staged_paths.len(), 1);
        // The native clipboard writer records the successful write. History arrival alone
        // does not count as materialization when the receiving download policy is disabled.
        win.note_clipboard_materialized(&remote_on_win, false);

        // 1. Recapture of staged file path (even without UniSyncOrigin marker!) MUST be suppressed
        let no_marker_probe = ClipboardProbe {
            platform: Some(PlatformKind::Windows),
            source_app_name: Some("explorer".into()),
            ..Default::default()
        };
        assert!(win
            .capture_local_files(staged_paths.clone(), &no_marker_probe)
            .await
            .unwrap()
            .is_none());

        // 2. Immediate recapture of identical materialized content without origin marker MUST be suppressed
        let pasted_copy_dir = win_dir.path().join("desktop-paste");
        std::fs::create_dir_all(&pasted_copy_dir).unwrap();
        let desktop_readme = pasted_copy_dir.join("README.md");
        std::fs::write(&desktop_readme, payload).unwrap();
        assert!(win
            .capture_local_files(vec![desktop_readme.clone()], &no_marker_probe)
            .await
            .unwrap()
            .is_none());
        assert_eq!(win.storage.all_visible_items().unwrap().len(), 1);

        // Confirm Mac received NO echo back
        let echo_on_mac = tokio::time::timeout(std::time::Duration::from_millis(300), async {
            loop {
                match mac_events.recv().await {
                    Ok(EngineEvent::RemotePasteReceived(rec)) => return rec,
                    _ => continue,
                }
            }
        })
        .await;
        assert!(echo_on_mac.is_err(), "remote recapture must never echo back to origin");

        // 3. After an intervening local copy on Windows:
        //    - Recapturing the staged cache path STILL stays suppressed forever
        //    - Intentionally copying the user's pasted Desktop/README.md succeeds and syncs
        win.capture_local_text("intervening note".into(), None, None, &no_marker_probe)
            .await
            .unwrap()
            .expect("intervening text captured");
        assert!(
            win.capture_local_files(staged_paths.clone(), &no_marker_probe)
                .await
                .unwrap()
                .is_none(),
            "staged remote cache paths must never be recaptured even after intervening copies"
        );
        let intentional = win
            .capture_local_files(vec![desktop_readme], &no_marker_probe)
            .await
            .unwrap()
            .expect("intentional recopy of local pasted README.md after intervening copy should succeed");
        assert_ne!(intentional.id, original.id);

        // 4. On Mac, after an intervening capture, intentionally recopying README.md promotes the
        //    original single record instead of duplicating it and delivers a live update to Windows.
        mac.capture_local_text(
            "mac intervening".into(),
            None,
            None,
            &ClipboardProbe::default(),
        )
        .await
        .unwrap()
        .expect("mac intervening text");
        let promoted_mac = mac
            .capture_local_files(vec![mac_readme], &ClipboardProbe::default())
            .await
            .unwrap()
            .expect("intentional recopy on Mac should promote");
        assert_eq!(promoted_mac.id, original.id);
        let live_promoted_on_win = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                match win_events.recv().await {
                    Ok(EngineEvent::RemotePasteReceived(rec))
                        if rec.id == original.id && rec.updated_hlc == promoted_mac.updated_hlc =>
                    {
                        return rec;
                    }
                    _ => continue,
                }
            }
        })
        .await
        .expect("Windows should receive live update for Mac's intentional file recopy");
        assert_eq!(live_promoted_on_win.id, original.id);

        win.shutdown();
        mac.shutdown();
    }

    #[tokio::test]
    async fn journaled_unseen_offer_recovers_on_reconnect_without_stranding_or_leaking_to_other_peers()
    {
        let phone_dir = tempdir().unwrap();
        let mac_dir = tempdir().unwrap();
        let other_dir = tempdir().unwrap();

        let mut phone_cfg = config(phone_dir.path(), "AndroidPhone");
        phone_cfg.platform = PlatformKind::Android;
        let phone = UniSyncEngine::start(phone_cfg).await.unwrap();

        let mut mac_cfg = config(mac_dir.path(), "MacBook");
        mac_cfg.platform = PlatformKind::MacOs;
        mac_cfg.auto_accept_file_transfers = false;
        let mac = UniSyncEngine::start(mac_cfg).await.unwrap();

        let mut other_cfg = config(other_dir.path(), "OtherDevice");
        other_cfg.platform = PlatformKind::Windows;
        other_cfg.auto_accept_file_transfers = true;
        let other = UniSyncEngine::start(other_cfg).await.unwrap();

        pair(&phone, &mac).await;
        pair(&phone, &other).await;
        tokio::time::timeout(Duration::from_secs(10), async {
            while !phone.connected_peers().await.iter().any(|(id, _)| *id == mac.device_id())
                || !phone.connected_peers().await.iter().any(|(id, _)| *id == other.device_id())
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("phone connected to both mac and other device");

        // 1. Sender journals an outgoing image offer to Mac that Mac never received.
        //    Recovery re-offers with the exact same transfer_id, preserves manual consent on Mac,
        //    marks offer_confirmed once acknowledged, and never sends to OtherDevice.
        let img1 = phone_dir.path().join("vacation.jpg");
        std::fs::write(&img1, b"jpeg-photo-payload-1").unwrap();
        let (entries1, sources1, total1) =
            crate::transfer::collect_transfer_entries(std::slice::from_ref(&img1)).unwrap();
        let id1 = Uuid::now_v7();
        let now = now_unix_ms();
        let snap1 = TransferSnapshot {
            transfer_id: id1,
            direction: TransferDirection::Outgoing,
            peer_device_id: mac.device_id(),
            peer_device_name: "MacBook".into(),
            entries: entries1.clone(),
            total_files: 1,
            completed_files: 0,
            total_bytes: total1,
            transferred_bytes: 0,
            bytes_per_sec: 0,
            eta_secs: None,
            current_file: None,
            status: TransferStatus::Offered,
            note: Some("vacation photo".into()),
            save_dir: None,
            saved_paths: Vec::new(),
            error: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        let (tx1, rx1) = oneshot::channel();
        let (flag1, notify1) = phone
            .transfers
            .insert_outgoing_offer(snap1, sources1, tx1, Some("vacation photo".into()), vec![])
            .unwrap();
        assert!(mac.get_transfer(id1).is_none());

        let worker1 = {
            let eng = phone.clone();
            let mac_id = mac.device_id();
            tokio::spawn(async move {
                eng.run_outgoing_transfer_worker(id1, mac_id, entries1, flag1, notify1, rx1, true)
                    .await;
            })
        };

        tokio::time::timeout(Duration::from_secs(10), async {
            while !mac
                .get_transfer(id1)
                .is_some_and(|s| s.status == TransferStatus::Offered)
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("mac should receive re-offered transfer in Offered state");

        tokio::time::timeout(Duration::from_secs(5), async {
            while !phone.transfers.is_offer_confirmed(id1) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("sender should persist offer_confirmed after receiver ack");

        assert_eq!(
            mac.get_transfer(id1).unwrap().peer_device_id,
            phone.device_id()
        );
        assert_eq!(
            mac.get_transfer(id1).unwrap().note.as_deref(),
            Some("vacation photo")
        );
        assert!(
            other.list_transfers().is_empty(),
            "re-offer must never fan out to other circle devices"
        );

        mac.accept_transfer(id1, None).await.unwrap();
        tokio::time::timeout(Duration::from_secs(15), worker1)
            .await
            .expect("worker1 completes")
            .unwrap();
        assert_eq!(
            phone.get_transfer(id1).unwrap().status,
            TransferStatus::Completed
        );
        let mac_done1 = mac.get_transfer(id1).unwrap();
        assert_eq!(mac_done1.status, TransferStatus::Completed);
        assert_eq!(mac_done1.saved_paths.len(), 1);
        assert_eq!(
            std::fs::read(&mac_done1.saved_paths[0]).unwrap(),
            b"jpeg-photo-payload-1"
        );
        assert!(other.list_transfers().is_empty());

        // 2. Practical connection interruption: live unconfirmed offer to Mac while QUIC link drops,
        //    then Mac reconnects and auto-accepts; completes once with no duplicate copy and zero leaks.
        mac.transfers.configure(true, None);
        let img2 = phone_dir.path().join("burst.jpg");
        std::fs::write(&img2, b"jpeg-photo-payload-2").unwrap();
        let (entries2, sources2, total2) =
            crate::transfer::collect_transfer_entries(std::slice::from_ref(&img2)).unwrap();
        let id2 = Uuid::now_v7();
        let now2 = now_unix_ms();
        let snap2 = TransferSnapshot {
            transfer_id: id2,
            direction: TransferDirection::Outgoing,
            peer_device_id: mac.device_id(),
            peer_device_name: "MacBook".into(),
            entries: entries2.clone(),
            total_files: 1,
            completed_files: 0,
            total_bytes: total2,
            transferred_bytes: 0,
            bytes_per_sec: 0,
            eta_secs: None,
            current_file: None,
            status: TransferStatus::Offered,
            note: None,
            save_dir: None,
            saved_paths: Vec::new(),
            error: None,
            created_at_ms: now2,
            updated_at_ms: now2,
        };
        let (tx2, rx2) = oneshot::channel();
        let (flag2, notify2) = phone
            .transfers
            .insert_outgoing_offer(snap2, sources2, tx2, None, vec![])
            .unwrap();

        if let Some(link) = phone.peer_links.read().await.get(&mac.device_id()).cloned() {
            if let Some(quic) = link.quic.as_ref() {
                quic.close(0u32.into(), b"simulated wifi drop");
            }
        }
        let worker2 = {
            let eng = phone.clone();
            let mac_id = mac.device_id();
            tokio::spawn(async move {
                eng.run_outgoing_transfer_worker(id2, mac_id, entries2, flag2, notify2, rx2, false)
                    .await;
            })
        };

        phone
            .connect_peer_quic(mac.device_id(), mac.local_quic_addr())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(15), worker2)
            .await
            .expect("worker2 recovers on reconnect and completes")
            .unwrap();
        assert_eq!(
            phone.get_transfer(id2).unwrap().status,
            TransferStatus::Completed
        );
        let mac_done2 = mac.get_transfer(id2).unwrap();
        assert_eq!(mac_done2.status, TransferStatus::Completed);
        assert_eq!(mac_done2.saved_paths.len(), 1);
        assert_eq!(
            std::fs::read(&mac_done2.saved_paths[0]).unwrap(),
            b"jpeg-photo-payload-2"
        );
        assert!(!mac_dir.path().join("downloads/burst (2).jpg").exists());
        assert!(
            other.list_transfers().is_empty(),
            "other online device must never receive transfers intended for Mac"
        );

        other.shutdown();
        mac.shutdown();
        phone.shutdown();
    }

    #[tokio::test]
    async fn duplicate_reoffer_is_idempotent_and_preserves_binding_consent_and_terminal_states() {
        let a_dir = tempdir().unwrap();
        let b_dir = tempdir().unwrap();
        let c_dir = tempdir().unwrap();

        let a = UniSyncEngine::start(config(a_dir.path(), "Android"))
            .await
            .unwrap();
        let mut b_cfg = config(b_dir.path(), "Mac");
        b_cfg.auto_accept_file_transfers = false;
        let b = UniSyncEngine::start(b_cfg).await.unwrap();
        let c = UniSyncEngine::start(config(c_dir.path(), "ThirdPeer"))
            .await
            .unwrap();

        pair(&a, &b).await;
        pair(&a, &c).await;

        let make_offer = |id, sender_id, name: &str, bytes: u64, unix_mode: Option<u32>| {
            WireMessage::FileTransferOffer {
                transfer_id: id,
                sender_device_id: sender_id,
                sender_device_name: "Sender".into(),
                entries: vec![TransferFileEntry {
                    file_index: 0,
                    relative_path: name.into(),
                    size_bytes: bytes,
                    is_dir: false,
                    unix_mode,
                    mime_type: None,
                }],
                total_bytes: bytes,
                note: None,
                created_at_ms: now_unix_ms(),
            }
        };

        let mut b_events = b.subscribe();

        // 1. Duplicate offer while Offered: returns FileTransferAck(ok=true), emits zero extra
        //    events, and does not auto-accept even if auto_accept is enabled afterward.
        let id_offered = Uuid::now_v7();
        let first_reply = b
            .handle_trusted_message(a.device_id(), make_offer(id_offered, a.device_id(), "pic.png", 10, None))
            .await;
        assert!(matches!(
            first_reply,
            Some(WireMessage::FileTransferAck {
                transfer_id,
                file_index: None,
                ok: true,
                ..
            }) if transfer_id == id_offered
        ));
        let ev = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(EngineEvent::FileTransferUpdated(s)) = b_events.recv().await {
                    if s.transfer_id == id_offered {
                        return s;
                    }
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(ev.status, TransferStatus::Offered);

        b.transfers.configure(true, None);
        let dup_reply = b
            .handle_trusted_message(a.device_id(), make_offer(id_offered, a.device_id(), "pic.png", 10, None))
            .await;
        assert!(matches!(
            dup_reply,
            Some(WireMessage::FileTransferAck {
                transfer_id,
                file_index: None,
                ok: true,
                ..
            }) if transfer_id == id_offered
        ));
        // Wrong peer sending a duplicate or oversized offer with a's transfer_id is silently ignored.
        assert!(b
            .handle_trusted_message(
                c.device_id(),
                make_offer(id_offered, c.device_id(), "evil.bin", u64::MAX, None),
            )
            .await
            .is_none());
        // Query from wrong peer leaks nothing; query(None) from original sender returns FileTransferAck.
        assert!(b
            .handle_trusted_message(
                c.device_id(),
                WireMessage::FileTransferQuery {
                    transfer_id: id_offered,
                    file_index: None,
                },
            )
            .await
            .is_none());
        assert!(matches!(
            b.handle_trusted_message(
                a.device_id(),
                WireMessage::FileTransferQuery {
                    transfer_id: id_offered,
                    file_index: None,
                },
            )
            .await,
            Some(WireMessage::FileTransferAck {
                transfer_id,
                file_index: None,
                ok: true,
                ..
            }) if transfer_id == id_offered
        ));
        let unexpected = tokio::time::timeout(Duration::from_millis(200), async {
            loop {
                if let Ok(EngineEvent::FileTransferUpdated(s)) = b_events.recv().await {
                    if s.transfer_id == id_offered {
                        return s;
                    }
                }
            }
        })
        .await;
        assert!(
            unexpected.is_err(),
            "duplicate or wrong-peer offer must not emit extra UI events or auto-accept"
        );
        let offered_snap = b.get_transfer(id_offered).unwrap();
        assert_eq!(offered_snap.status, TransferStatus::Offered);
        assert_eq!(offered_snap.peer_device_id, a.device_id());

        // 2. Duplicate offer while Transferring returns accepted=true without creating a second staging dir.
        b.accept_transfer(id_offered, None).await.unwrap();
        let part_before = b.transfers.partial_path(id_offered, 0).unwrap();
        let dup_transferring = b
            .handle_trusted_message(a.device_id(), make_offer(id_offered, a.device_id(), "pic.png", 10, None))
            .await;
        assert!(matches!(
            dup_transferring,
            Some(WireMessage::FileTransferResponse {
                transfer_id,
                accepted: true,
                ..
            }) if transfer_id == id_offered
        ));
        assert_eq!(
            b.transfers.partial_path(id_offered, 0).as_ref(),
            Some(&part_before)
        );

        // 3. Duplicate offer while Declined / Cancelled returns accepted=false and stays terminal.
        b.transfers.configure(false, None);
        let id_declined = Uuid::now_v7();
        b.handle_trusted_message(a.device_id(), make_offer(id_declined, a.device_id(), "d.png", 5, None))
            .await;
        b.decline_transfer(id_declined, Some("no thanks".into()))
            .await
            .unwrap();
        assert!(matches!(
            b.handle_trusted_message(a.device_id(), make_offer(id_declined, a.device_id(), "d.png", 5, None))
                .await,
            Some(WireMessage::FileTransferResponse {
                transfer_id,
                accepted: false,
                ..
            }) if transfer_id == id_declined
        ));
        assert_eq!(
            b.get_transfer(id_declined).unwrap().status,
            TransferStatus::Declined
        );

        let id_cancelled = Uuid::now_v7();
        b.handle_trusted_message(a.device_id(), make_offer(id_cancelled, a.device_id(), "c.png", 5, None))
            .await;
        b.cancel_transfer(id_cancelled, Some("aborted".into()))
            .await
            .unwrap();
        assert!(matches!(
            b.handle_trusted_message(a.device_id(), make_offer(id_cancelled, a.device_id(), "c.png", 5, None))
                .await,
            Some(WireMessage::FileTransferResponse {
                transfer_id,
                accepted: false,
                ..
            }) if transfer_id == id_cancelled
        ));
        assert_eq!(
            b.get_transfer(id_cancelled).unwrap().status,
            TransferStatus::Cancelled
        );

        // 4. Out-of-order cancel before delayed offer prevents resurrection or auto-accept.
        b.transfers.configure(true, None);
        let id_early_cancel = Uuid::now_v7();
        b.handle_trusted_message(
            a.device_id(),
            WireMessage::FileTransferCancel {
                transfer_id: id_early_cancel,
                reason: Some("sender cancelled".into()),
            },
        )
        .await;
        assert!(matches!(
            b.handle_trusted_message(
                a.device_id(),
                make_offer(id_early_cancel, a.device_id(), "late.png", 8, None),
            )
            .await,
            Some(WireMessage::FileTransferResponse {
                transfer_id,
                accepted: false,
                ..
            }) if transfer_id == id_early_cancel
        ));
        assert!(b.get_transfer(id_early_cancel).is_none());

        // 5. Consent guard: executable/script re-offer never auto-accepts even with auto_accept=true.
        let id_exec = Uuid::now_v7();
        b.handle_trusted_message(
            a.device_id(),
            make_offer(id_exec, a.device_id(), "run.sh", 12, Some(0o755)),
        )
        .await;
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(
            b.get_transfer(id_exec).unwrap().status,
            TransferStatus::Offered
        );

        c.shutdown();
        b.shutdown();
        a.shutdown();
    }

    #[tokio::test]
    async fn reoffer_never_resurrects_expired_declined_cancelled_or_completed_cleared_transfers() {
        let a_dir = tempdir().unwrap();
        let b_dir = tempdir().unwrap();
        let a = UniSyncEngine::start(config(a_dir.path(), "Android"))
            .await
            .unwrap();
        let mut b_cfg = config(b_dir.path(), "Mac");
        b_cfg.auto_accept_file_transfers = false;
        let b = UniSyncEngine::start(b_cfg).await.unwrap();
        pair(&a, &b).await;

        let make_offer = |id, name: &str, bytes: u64| WireMessage::FileTransferOffer {
            transfer_id: id,
            sender_device_id: a.device_id(),
            sender_device_name: "Android".into(),
            entries: vec![TransferFileEntry {
                file_index: 0,
                relative_path: name.into(),
                size_bytes: bytes,
                is_dir: false,
                unix_mode: None,
                mime_type: None,
            }],
            total_bytes: bytes,
            note: None,
            created_at_ms: now_unix_ms(),
        };

        // 1. Declined + clear_finished -> late re-offer with auto_accept=true must NOT resurrect.
        let id_declined = Uuid::now_v7();
        b.handle_trusted_message(a.device_id(), make_offer(id_declined, "declined.jpg", 4))
            .await;
        b.decline_transfer(id_declined, Some("declined".into()))
            .await
            .unwrap();
        b.clear_finished_transfers();
        assert!(b.get_transfer(id_declined).is_none());
        b.transfers.configure(true, None);
        assert!(matches!(
            b.handle_trusted_message(a.device_id(), make_offer(id_declined, "declined.jpg", 4))
                .await,
            Some(WireMessage::FileTransferResponse {
                transfer_id,
                accepted: false,
                ..
            }) if transfer_id == id_declined
        ));
        assert!(b.get_transfer(id_declined).is_none());

        // 2. Cancelled + clear_finished -> late re-offer must NOT resurrect.
        b.transfers.configure(false, None);
        let id_cancelled = Uuid::now_v7();
        b.handle_trusted_message(a.device_id(), make_offer(id_cancelled, "cancelled.jpg", 4))
            .await;
        b.cancel_transfer(id_cancelled, Some("cancelled".into()))
            .await
            .unwrap();
        b.clear_finished_transfers();
        b.transfers.configure(true, None);
        assert!(matches!(
            b.handle_trusted_message(a.device_id(), make_offer(id_cancelled, "cancelled.jpg", 4))
                .await,
            Some(WireMessage::FileTransferResponse {
                transfer_id,
                accepted: false,
                ..
            }) if transfer_id == id_cancelled
        ));
        assert!(b.get_transfer(id_cancelled).is_none());

        // 3. Completed + clear_finished -> late re-offer and query report completed with ZERO duplicate copies.
        let completed_src = a_dir.path().join("done.jpg");
        std::fs::write(&completed_src, b"done-bytes").unwrap();
        let sent = a
            .send_files_to_peer(b.device_id(), vec![completed_src.clone()], None)
            .await
            .unwrap();
        let id_completed = sent.transfer_id;
        tokio::time::timeout(Duration::from_secs(15), async {
            while a.get_transfer(id_completed).unwrap().status != TransferStatus::Completed
                || b
                    .get_transfer(id_completed)
                    .is_none_or(|s| s.status != TransferStatus::Completed)
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("completed transfer finishes");
        b.clear_finished_transfers();
        assert!(b.get_transfer(id_completed).is_none());
        assert!(matches!(
            b.handle_trusted_message(a.device_id(), make_offer(id_completed, "done.jpg", 10))
                .await,
            Some(WireMessage::FileTransferResponse {
                transfer_id,
                accepted: true,
                ..
            }) if transfer_id == id_completed
        ));
        assert!(matches!(
            b.handle_trusted_message(
                a.device_id(),
                WireMessage::FileTransferQuery {
                    transfer_id: id_completed,
                    file_index: Some(0),
                },
            )
            .await,
            Some(WireMessage::FileTransferCheckpoint {
                transfer_id,
                file_index: 0,
                completed: true,
                ..
            }) if transfer_id == id_completed
        ));
        assert!(b.get_transfer(id_completed).is_none());
        assert!(!b_dir.path().join("downloads/done (2).jpg").exists());

        // 4. Expired incoming offer (both pruned and on-demand) -> late re-offer must NOT resurrect.
        b.transfers.configure(false, None);
        let id_expired_pruned = Uuid::now_v7();
        b.handle_trusted_message(a.device_id(), make_offer(id_expired_pruned, "old1.jpg", 4))
            .await;
        b.transfers.backdate_offer_for_test(id_expired_pruned, 1);
        b.transfers.prune_expired_incoming();
        assert!(b.get_transfer(id_expired_pruned).is_none());
        b.transfers.configure(true, None);
        assert!(matches!(
            b.handle_trusted_message(a.device_id(), make_offer(id_expired_pruned, "old1.jpg", 4))
                .await,
            Some(WireMessage::FileTransferResponse {
                transfer_id,
                accepted: false,
                ..
            }) if transfer_id == id_expired_pruned
        ));
        assert!(b.get_transfer(id_expired_pruned).is_none());

        b.transfers.configure(false, None);
        let id_expired_live = Uuid::now_v7();
        b.handle_trusted_message(a.device_id(), make_offer(id_expired_live, "old2.jpg", 4))
            .await;
        b.transfers.backdate_offer_for_test(id_expired_live, 1);
        assert!(b.accept_transfer(id_expired_live, None).await.is_err());
        assert!(matches!(
            b.handle_trusted_message(
                a.device_id(),
                WireMessage::FileTransferQuery {
                    transfer_id: id_expired_live,
                    file_index: None,
                },
            )
            .await,
            Some(WireMessage::FileTransferResponse {
                transfer_id,
                accepted: false,
                ..
            }) if transfer_id == id_expired_live
        ));
        assert!(b.get_transfer(id_expired_live).is_none());

        // 5. Sender-side prepare_reoffer guards: accepted, confirmed, wrong peer, expired, modified source.
        let src_guard = a_dir.path().join("guard.jpg");
        std::fs::write(&src_guard, b"guard-1").unwrap();
        let (entries_g, sources_g, total_g) =
            crate::transfer::collect_transfer_entries(std::slice::from_ref(&src_guard)).unwrap();
        let id_guard = Uuid::now_v7();
        let now = now_unix_ms();
        let snap_g = TransferSnapshot {
            transfer_id: id_guard,
            direction: TransferDirection::Outgoing,
            peer_device_id: b.device_id(),
            peer_device_name: "Mac".into(),
            entries: entries_g,
            total_files: 1,
            completed_files: 0,
            total_bytes: total_g,
            transferred_bytes: 0,
            bytes_per_sec: 0,
            eta_secs: None,
            current_file: None,
            status: TransferStatus::Offered,
            note: None,
            save_dir: None,
            saved_paths: Vec::new(),
            error: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        let (tx_g, _rx_g) = oneshot::channel();
        a.transfers
            .insert_outgoing(snap_g, sources_g, tx_g)
            .unwrap();
        // Wrong peer is never allowed to trigger re-offer.
        let fake_peer = DeviceId::from_ed25519_pub(&[9u8; 32]);
        assert!(matches!(
            a.transfers.prepare_reoffer(id_guard, fake_peer),
            ReofferPlan::NotNeeded
        ));
        // Valid peer before confirmation is allowed.
        assert!(matches!(
            a.transfers.prepare_reoffer(id_guard, b.device_id()),
            ReofferPlan::Send { .. }
        ));
        // Modified source file aborts re-offer.
        std::fs::write(&src_guard, b"guard-modified-length").unwrap();
        assert!(matches!(
            a.transfers.prepare_reoffer(id_guard, b.device_id()),
            ReofferPlan::Abort {
                status: TransferStatus::Failed,
                ..
            }
        ));
        // Expired outgoing offer aborts re-offer.
        a.transfers.backdate_offer_for_test(id_guard, 1);
        assert!(matches!(
            a.transfers.prepare_reoffer(id_guard, b.device_id()),
            ReofferPlan::Abort {
                status: TransferStatus::Failed,
                ..
            }
        ));
        // Once confirmed or accepted, re-offer is never needed.
        a.transfers.mark_offer_confirmed(id_guard);
        assert!(matches!(
            a.transfers.prepare_reoffer(id_guard, b.device_id()),
            ReofferPlan::NotNeeded
        ));

        b.shutdown();
        a.shutdown();
    }
}

#[cfg(test)]
#[path = "engine/transfer_restart_tests.rs"]
mod transfer_restart_tests;

#[cfg(test)]
mod private_save_tests {
    use super::transfer_recovery_tests::config;
    use super::*;

    #[tokio::test]
    async fn a_private_save_never_joins_a_shared_code() {
        let dir = tempfile::tempdir().unwrap();
        let engine = UniSyncEngine::start(config(dir.path(), "Code"))
            .await
            .unwrap();
        let probe = ClipboardProbe::default();
        let shared = engine
            .capture_local_text("482910".into(), None, None, &probe)
            .await
            .unwrap()
            .expect("captured");
        let (circle, _) = engine.circle_id_and_epoch().unwrap();
        // The shared record and its replica revision, as stored.
        let stored = || {
            let record = engine.storage.get_item(shared.id).unwrap().unwrap();
            let revision = engine
                .storage
                .replica_for_delivery(circle, shared.id)
                .unwrap()
                .expect("shared revision");
            let mut bytes = Vec::new();
            ciborium::into_writer(&(record, revision), &mut bytes).unwrap();
            bytes
        };
        let before = stored();

        let saved = engine
            .capture_private_text("482910".into(), &probe)
            .await
            .unwrap()
            .expect("saved");

        assert_ne!(saved.id, shared.id);
        assert!(stored() == before, "the shared item changed");
        assert!(engine
            .storage
            .replica_for_delivery(circle, saved.id)
            .unwrap()
            .is_none());
        engine.shutdown();
    }

    #[tokio::test]
    async fn a_shared_save_after_a_private_one_is_offered_to_peers() {
        let dir = tempfile::tempdir().unwrap();
        let engine = UniSyncEngine::start(config(dir.path(), "Code"))
            .await
            .unwrap();
        let probe = ClipboardProbe::default();
        let private = engine
            .capture_private_text("482910".into(), &probe)
            .await
            .unwrap()
            .expect("saved");
        let shared = engine
            .capture_local_text("482910".into(), None, None, &probe)
            .await
            .unwrap()
            .expect("captured");
        assert_ne!(shared.id, private.id);

        let (circle, _) = engine.circle_id_and_epoch().unwrap();
        let offered: Vec<Uuid> = engine
            .storage
            .pending_replicas(
                circle,
                DeviceId([9; 16]),
                PlatformKind::Linux,
                &crate::storage::ReplicaAudience::all(),
                "",
                32,
            )
            .unwrap()
            .into_iter()
            .map(|(_, state)| state.base.id)
            .collect();
        assert_eq!(offered, vec![shared.id]);
        engine.shutdown();
    }

    #[tokio::test]
    async fn a_local_only_capture_leaves_a_shared_code_alone() {
        let dir = tempfile::tempdir().unwrap();
        let engine = UniSyncEngine::start(config(dir.path(), "Code"))
            .await
            .unwrap();
        let shared = engine
            .capture_local_text("482910".into(), None, None, &ClipboardProbe::default())
            .await
            .unwrap()
            .expect("captured");
        let (circle, _) = engine.circle_id_and_epoch().unwrap();
        let stored = || {
            let record = engine.storage.get_item(shared.id).unwrap().unwrap();
            let revision = engine
                .storage
                .replica_for_delivery(circle, shared.id)
                .unwrap()
                .expect("shared revision");
            let mut bytes = Vec::new();
            ciborium::into_writer(&(record, revision), &mut bytes).unwrap();
            bytes
        };
        let before = stored();

        // A remote desktop's clipboard is captured automatically and kept on this device.
        let remote_desktop = ClipboardProbe {
            advertised_formats: vec!["dyn.com.rustdesk.owner".into()],
            source_app_name: Some("Remote Desktop".into()),
            ..Default::default()
        };
        let local = engine
            .capture_local_text("482910".into(), None, None, &remote_desktop)
            .await
            .unwrap()
            .expect("captured");

        assert_ne!(local.id, shared.id);
        assert!(stored() == before, "the shared item changed");
        engine.shutdown();
    }
}

#[cfg(test)]
mod pairing_rotation_tests {
    use super::transfer_recovery_tests::config;
    use super::*;
    use crate::pairing::{PairingInitiatorSession, MAX_PAIRING_FAILURES};
    use tempfile::tempdir;

    #[tokio::test]
    async fn default_ttls_and_qr_flow_are_preserved() {
        assert_eq!(DEFAULT_PIN_PAIRING_TTL_SECS, 30);
        assert_eq!(DEFAULT_QR_PAIRING_TTL_SECS, 180);

        let a_dir = tempdir().unwrap();
        let b_dir = tempdir().unwrap();
        let host = UniSyncEngine::start(config(a_dir.path(), "DeskAlpha"))
            .await
            .unwrap();
        let joiner = UniSyncEngine::start(config(b_dir.path(), "PeerBeta"))
            .await
            .unwrap();

        let before = now_unix_ms();
        let qr_offer = host
            .start_pairing_acceptor(PairingMode::QrSecret, DEFAULT_QR_PAIRING_TTL_SECS)
            .unwrap();
        let qr_uri = qr_offer.qr_uri.expect("qr uri");
        assert!(qr_offer.pin6.is_none());
        assert!(qr_offer.expires_at_ms >= before + 175_000);

        // Cancelling Pin6 must not disarm an active QR offer.
        host.cancel_pairing_acceptor(Some(PairingMode::Pin6));
        let joined = joiner.pair_with_qr_uri(&qr_uri).await.unwrap();
        assert_eq!(joined.device_name, "DeskAlpha");
        assert_eq!(host.active_members().len(), 2);
        assert_eq!(joiner.active_members().len(), 2);

        host.shutdown();
        joiner.shutdown();
    }

    /// Waits for `engine` to ask its user about a joining device.
    async fn prompt(engine: &UniSyncEngine) -> NearbyPairingPrompt {
        for _ in 0..200 {
            if let Some(prompt) = engine.nearby_pairing_prompt() {
                return prompt;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        panic!("no pairing prompt appeared");
    }

    #[tokio::test]
    async fn a_join_fails_when_the_circle_changed_after_it_was_confirmed() {
        let dirs: Vec<_> = (0..3).map(|_| tempdir().unwrap()).collect();
        let host = UniSyncEngine::start(config(dirs[0].path(), "DeskAlpha"))
            .await
            .unwrap();
        let joiner = UniSyncEngine::start(config(dirs[1].path(), "PeerBeta"))
            .await
            .unwrap();
        let other = UniSyncEngine::start(config(dirs[2].path(), "GuestGamma"))
            .await
            .unwrap();
        let shown = joiner.pairing_join_details(None).unwrap();
        assert!(!shown.leaves_circle);

        // The Circle changes while the host's user is still deciding.
        let offer = host.offer_pairing(PairingMode::QrSecret, 60).unwrap();
        let uri = offer.qr_uri.unwrap();
        let link = joiner.pairing_join_details(Some(&uri)).unwrap();
        assert_eq!(link.device_name.as_deref(), Some("DeskAlpha"));
        let join = tokio::spawn({
            let (joiner, uri) = (joiner.clone(), uri.clone());
            async move {
                let consent = JoinConsent {
                    replace_circle: true,
                    circle: Some(link.circle),
                };
                joiner.join_with_qr_uri(&uri, consent).await
            }
        });
        let request = prompt(&host).await;
        assert!(request.incoming && request.verification_code.is_empty());
        assert_eq!(request.device_name, "PeerBeta");
        assert_eq!(host.active_members().len(), 1, "nothing changes before approval");
        joiner
            .circle
            .write()
            .unwrap()
            .as_mut()
            .unwrap()
            .add_member(&joiner.identity, other.local_profile())
            .unwrap();
        let changed = joiner.circle_snapshot();
        host.respond_to_nearby_pairing(request.request_id, true)
            .unwrap();
        assert!(matches!(
            join.await.unwrap(),
            Err(EngineError::CircleChanged)
        ));
        assert_eq!(joiner.circle_snapshot(), changed);

        // A confirmation of the earlier Circle is refused before anything is sent.
        let pin = host.offer_pairing(PairingMode::Pin6, 60).unwrap().pin6.unwrap();
        let address = host.local_quic_addr().to_string();
        let stale = JoinConsent {
            replace_circle: true,
            circle: Some(shown.circle),
        };
        assert!(matches!(
            joiner.join_with_pin(&address, &pin, None, stale).await,
            Err(EngineError::CircleChanged)
        ));
        assert!(host.nearby_pairing_prompt().is_none());
        // Leaving a shared Circle always needs its own agreement.
        assert!(joiner.pair_with_pin(host.local_quic_addr(), &pin).await.is_err());
        assert_eq!(joiner.circle_snapshot(), changed);

        for engine in [host, joiner, other] {
            engine.shutdown();
        }
    }

    #[tokio::test]
    async fn an_approval_is_not_used_for_a_circle_that_changed_meanwhile() {
        let dirs: Vec<_> = (0..3).map(|_| tempdir().unwrap()).collect();
        let host = UniSyncEngine::start(config(dirs[0].path(), "DeskAlpha"))
            .await
            .unwrap();
        let joiner = UniSyncEngine::start(config(dirs[1].path(), "PeerBeta"))
            .await
            .unwrap();
        let other = UniSyncEngine::start(config(dirs[2].path(), "GuestGamma"))
            .await
            .unwrap();
        let before = joiner.circle_snapshot();
        let pin = host.offer_pairing(PairingMode::Pin6, 60).unwrap().pin6.unwrap();
        let address = host.local_quic_addr();
        let join = tokio::spawn({
            let joiner = joiner.clone();
            async move { joiner.pair_with_pin(address, &pin).await }
        });
        let request = prompt(&host).await;
        host.circle
            .write()
            .unwrap()
            .as_mut()
            .unwrap()
            .add_member(&host.identity, other.local_profile())
            .unwrap();
        let changed = host.circle_snapshot();
        host.respond_to_nearby_pairing(request.request_id, true)
            .unwrap();
        let error = join.await.unwrap().unwrap_err();
        assert!(error.to_string().contains("changed during pairing"), "{error}");
        assert_eq!(host.circle_snapshot(), changed);
        assert_eq!(joiner.circle_snapshot(), before);
        for engine in [host, joiner, other] {
            engine.shutdown();
        }
    }

    #[tokio::test]
    async fn cancel_and_pin_rotation_preserve_outstanding_handshakes_and_disarm_new_intents() {
        let a_dir = tempdir().unwrap();
        let b_dir = tempdir().unwrap();
        let c_dir = tempdir().unwrap();
        let host = UniSyncEngine::start(config(a_dir.path(), "DeskAlpha"))
            .await
            .unwrap();
        let joiner = UniSyncEngine::start(config(b_dir.path(), "PeerBeta"))
            .await
            .unwrap();
        let bystander = UniSyncEngine::start(config(c_dir.path(), "GuestGamma"))
            .await
            .unwrap();

        // 1. Arm a 30s PIN and start a real QUIC SPAKE2 handshake up to Offer.
        let offer1 = host
            .start_pairing_acceptor(PairingMode::Pin6, DEFAULT_PIN_PAIRING_TTL_SECS)
            .unwrap();
        let pin1 = offer1.pin6.clone().unwrap();

        let conn = joiner
            .quic
            .connect_for_pairing(host.local_quic_addr())
            .await
            .unwrap();
        let (send, recv) = conn.open_bi().await.unwrap();
        let mut send = PeerSendStream::Quic(send);
        let mut recv = PeerRecvStream::Quic(recv);

        let mut session = PairingInitiatorSession::start(
            joiner.identity.clone(),
            joiner.local_profile(),
            PairingMode::Pin6,
            pin1.as_bytes(),
        );
        send.write_wire(&WireMessage::Pairing(PairingMessage::Intent(
            session.intent().clone(),
        )))
        .await
        .unwrap();
        let wire_offer = match recv.read_wire().await.unwrap() {
            Some(WireMessage::Pairing(PairingMessage::Offer(o))) => o,
            other => panic!("expected pairing offer, got {other:?}"),
        };
        let proof = session.handle_offer(&wire_offer).unwrap();

        // 2. Rotate to PIN #2 and then disarm PIN #2 while joiner's handshake is in flight.
        let offer2 = host
            .start_pairing_acceptor(PairingMode::Pin6, DEFAULT_PIN_PAIRING_TTL_SECS)
            .unwrap();
        let pin2 = offer2.pin6.unwrap();
        host.cancel_pairing_acceptor(Some(PairingMode::Pin6));

        // A brand-new device cannot use the disarmed PIN #2.
        let rejected = bystander.pair_with_pin(host.local_quic_addr(), &pin2).await;
        assert!(rejected.is_err());

        // 3. The already-started handshake for PIN #1 still completes Proof -> Commit cleanly!
        send.write_wire(&WireMessage::Pairing(PairingMessage::Proof(proof)))
            .await
            .unwrap();
        let commit = match recv.read_wire().await.unwrap() {
            Some(WireMessage::Pairing(PairingMessage::Commit(c))) => c,
            other => panic!("expected pairing commit, got {other:?}"),
        };
        send.finish().await;
        let (circle, peer) = session.handle_commit(&commit).unwrap();
        assert_eq!(peer.device_name, "DeskAlpha");
        assert_eq!(circle.active_members().len(), 2);
        assert_eq!(host.active_members().len(), 2);

        // And host's pending_pairing stays disarmed after commit.
        assert!(host.pending_pairing.lock().expect("pairing lock").is_none());

        host.shutdown();
        joiner.shutdown();
        bystander.shutdown();
    }

    #[tokio::test]
    async fn repeated_wrong_pin_probes_across_rotations_lock_out_until_local_reset() {
        let a_dir = tempdir().unwrap();
        let b_dir = tempdir().unwrap();
        let host = UniSyncEngine::start(config(a_dir.path(), "DeskAlpha"))
            .await
            .unwrap();
        let attacker = UniSyncEngine::start(config(b_dir.path(), "ProbeNode"))
            .await
            .unwrap();

        for _ in 0..MAX_PAIRING_FAILURES {
            let offer = host
                .start_pairing_acceptor(PairingMode::Pin6, DEFAULT_PIN_PAIRING_TTL_SECS)
                .unwrap();
            let real_pin = offer.pin6.unwrap();
            let wrong_pin = if real_pin == "000000" {
                "999999"
            } else {
                "000000"
            };
            let res = attacker
                .pair_with_pin(host.local_quic_addr(), wrong_pin)
                .await;
            assert!(res.is_err());
        }

        // Next rotation must refuse with LockedOut even though wrong-PIN client dropped before Proof.
        let locked = host.start_pairing_acceptor(PairingMode::Pin6, DEFAULT_PIN_PAIRING_TTL_SECS);
        assert!(matches!(locked, Err(EngineError::Pairing(PairingError::LockedOut))));

        // Local reset restores pairing cleanly.
        host.reset_pairing_lockout();
        let recovered = host
            .start_pairing_acceptor(PairingMode::Pin6, DEFAULT_PIN_PAIRING_TTL_SECS)
            .unwrap();
        assert!(recovered.pin6.is_some());

        host.shutdown();
        attacker.shutdown();
    }

    #[tokio::test]
    async fn retry_transfer_against_offline_peer_stays_failed_until_peer_returns() {
        let sender_dir = tempdir().unwrap();
        let recv_dir = tempdir().unwrap();
        let download_dir = tempdir().unwrap();

        let mut recv_cfg = config(recv_dir.path(), "RetryReceiver");
        recv_cfg.download_dir = download_dir.path().to_path_buf();
        recv_cfg.auto_accept_file_transfers = true;

        let sender = UniSyncEngine::start(config(sender_dir.path(), "RetrySender"))
            .await
            .unwrap();
        let receiver = UniSyncEngine::start(recv_cfg.clone()).await.unwrap();
        let receiver_id = receiver.device_id();

        let pin = sender
            .start_pairing_acceptor(PairingMode::Pin6, 60)
            .unwrap()
            .pin6
            .unwrap();
        receiver
            .pair_with_pin(sender.local_quic_addr(), &pin)
            .await
            .unwrap();

        // Shut down receiver and wait for sender to see the disconnect.
        receiver.shutdown();
        drop(receiver);
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !sender.connected_peers().await.is_empty() {
                tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            }
        })
        .await
        .unwrap();

        // Seed a Failed outgoing transfer on sender.
        let payload_path = sender_dir.path().join("retry_payload.bin");
        std::fs::write(&payload_path, b"retry-content-verified").unwrap();
        let (entries, source_map, total_bytes) =
            crate::transfer::collect_transfer_entries(std::slice::from_ref(&payload_path)).unwrap();
        let transfer_id = Uuid::now_v7();
        let now = now_unix_ms();
        let failed_snap = TransferSnapshot {
            transfer_id,
            direction: TransferDirection::Outgoing,
            peer_device_id: receiver_id,
            peer_device_name: "RetryReceiver".into(),
            entries,
            total_files: 1,
            completed_files: 0,
            total_bytes,
            transferred_bytes: 0,
            bytes_per_sec: 0,
            eta_secs: None,
            current_file: None,
            status: TransferStatus::Failed,
            note: None,
            save_dir: None,
            saved_paths: Vec::new(),
            error: Some("initial network drop".into()),
            created_at_ms: now,
            updated_at_ms: now,
        };
        let (tx, _rx) = tokio::sync::oneshot::channel();
        sender
            .transfers
            .insert_outgoing(failed_snap, source_map, tx)
            .unwrap();

        // Retrying while receiver is offline must return Err AND keep status == Failed!
        assert!(sender.retry_transfer(transfer_id).await.is_err());
        assert_eq!(
            sender.get_transfer(transfer_id).unwrap().status,
            TransferStatus::Failed,
            "failed retry against offline peer must not strand transfer in Offered"
        );

        // Once receiver restarts and reconnects, retry_transfer succeeds and delivers the file.
        let restarted = UniSyncEngine::start(recv_cfg).await.unwrap();
        let mut rx_events = restarted.subscribe();
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            while sender.connected_peers().await.is_empty() {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("peer reconnected");

        let retried = sender.retry_transfer(transfer_id).await.unwrap();
        assert_eq!(retried.status, TransferStatus::Offered);

        let completed = tokio::time::timeout(std::time::Duration::from_secs(15), async {
            loop {
                if let Ok(EngineEvent::FileTransferUpdated(snap)) = rx_events.recv().await {
                    if snap.transfer_id == transfer_id && snap.status == TransferStatus::Completed {
                        return snap;
                    }
                }
            }
        })
        .await
        .expect("retried transfer completed");
        assert_eq!(completed.saved_paths.len(), 1);
        assert_eq!(
            std::fs::read(&completed.saved_paths[0]).unwrap(),
            b"retry-content-verified"
        );

        restarted.shutdown();
        sender.shutdown();
    }

    #[cfg(feature = "iroh-transport")]
    #[test]
    fn shutdown_closes_iroh_endpoint_cleanly_from_non_tokio_thread() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let dir = tempdir().unwrap();
        let mut cfg = config(dir.path(), "IrohShutdownNode");
        cfg.enable_iroh = true;
        let engine = rt.block_on(UniSyncEngine::start(cfg)).unwrap();
        let transport = engine
            .iroh
            .read()
            .expect("iroh lock")
            .clone()
            .expect("iroh transport must bind with Minimal preset");
        assert!(!transport.endpoint().is_closed());

        // Invoke shutdown directly from a plain non-Tokio OS thread (matching Tauri's main UI
        // thread / FFI) without blocking any of the MultiThread runtime's worker threads.
        engine.shutdown();
        assert!(
            transport.endpoint().is_closed(),
            "iroh::Endpoint must be closed before MultiThread shutdown() returns"
        );
        drop(transport);
        drop(engine);
        rt.shutdown_timeout(std::time::Duration::from_secs(2));
    }

    #[cfg(feature = "iroh-transport")]
    #[test]
    fn shutdown_from_non_tokio_thread_does_not_deadlock_current_thread_runtime() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let dir = tempdir().unwrap();
        let mut cfg = config(dir.path(), "IrohCurrentThreadNode");
        cfg.enable_iroh = true;
        let engine = rt.block_on(UniSyncEngine::start(cfg)).unwrap();
        let transport = engine
            .iroh
            .read()
            .expect("iroh lock")
            .clone()
            .expect("iroh transport must bind with Minimal preset");

        // While the CurrentThread runtime is idle (not polling), calling shutdown() from a plain
        // OS thread must return immediately without deadlocking in `Handle::block_on`.
        let engine_for_thread = engine.clone();
        std::thread::spawn(move || {
            engine_for_thread.shutdown();
        })
        .join()
        .expect("shutdown thread panicked");

        rt.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while !transport.endpoint().is_closed() {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("spawned close task closes iroh endpoint once runtime polls");
        });
        drop(transport);
        drop(engine);
        rt.shutdown_timeout(std::time::Duration::from_secs(2));
    }

    #[tokio::test]
    async fn upgraded_otp_profile_allows_settings_and_removal_but_no_new_invalid_rules() {
        let dir = tempdir().unwrap();
        let mut original = OtpConfig::default();
        for pattern in ["(?=pin)", "["] {
            original.custom_rules.push(crate::otp::CustomOtpRule {
                id: format!("legacy-{}", original.custom_rules.len()),
                name: "Legacy".into(),
                pattern: pattern.into(),
                service_hint: None,
                enabled: true,
            });
        }
        save_otp_config_file(dir.path(), &original).unwrap();
        let engine = UniSyncEngine::start(config(dir.path(), "UpgradedOtp")).await.unwrap();
        let mut cfg = engine.otp_config();
        assert_eq!(cfg.custom_rules, original.custom_rules);
        cfg.enabled = false;
        cfg.auto_copy_incoming = false;
        let mut saved = engine.set_otp_config(cfg).unwrap();
        assert_eq!(saved.custom_rules, original.custom_rules);
        assert_eq!(load_otp_config_file(dir.path()), saved);
        let mut duplicate = saved.clone();
        duplicate.custom_rules.push(saved.custom_rules[0].clone());
        assert!(engine.set_otp_config(duplicate).is_err());
        let mut changed = saved.clone();
        changed.custom_rules[0].pattern = "(".into();
        assert!(engine.set_otp_config(changed).is_err());
        let removed = saved.custom_rules.remove(0);
        assert_eq!(engine.set_otp_config(saved.clone()).unwrap(), saved);
        let mut readded = saved.clone();
        readded.custom_rules.push(removed);
        assert!(engine.set_otp_config(readded).is_err());
        assert_eq!(load_otp_config_file(dir.path()), saved);
        saved.custom_rules.clear();
        assert_eq!(engine.set_otp_config(saved.clone()).unwrap(), saved);
        assert_eq!(load_otp_config_file(dir.path()), saved);
        engine.shutdown();
    }

    #[tokio::test]
    async fn otp_settings_validate_only_retained_rules_including_disabled_patterns() {
        let dir = tempdir().unwrap();
        let engine = UniSyncEngine::start(config(dir.path(), "OtpRuleBounds"))
            .await
            .unwrap();
        let mut cfg = engine.otp_config();
        cfg.custom_rules = (0..65)
            .map(|i| crate::otp::CustomOtpRule {
                id: i.to_string(),
                name: format!("rule-{i}"),
                pattern: if i == 64 { "[".into() } else { "a".into() },
                service_hint: None,
                enabled: i != 63,
            })
            .collect();
        cfg.custom_rules[63].pattern = format!("{}a", " ".repeat(511));
        let saved = engine
            .set_otp_config(cfg)
            .expect("ignore invalid 65th rule");
        assert_eq!(saved.custom_rules.len(), 64);
        assert_eq!(saved.custom_rules[63].pattern.len(), 512);

        let mut invalid = saved.clone();
        invalid.custom_rules[63].pattern.push(' ');
        assert!(engine.set_otp_config(invalid).is_err());
        assert_eq!(engine.otp_config(), saved);
        let raw = std::fs::read(dir.path().join(OTP_CONFIG_FILENAME)).unwrap();
        assert_eq!(serde_json::from_slice::<OtpConfig>(&raw).unwrap(), saved);
        engine.shutdown();
    }

    #[tokio::test]
    async fn set_otp_config_validates_custom_regex_rules_before_persisting() {
        let dir = tempdir().unwrap();
        let engine = UniSyncEngine::start(config(dir.path(), "OtpRegexNode"))
            .await
            .unwrap();

        // 1. Seed a valid baseline config with valid Rust regex custom rules.
        let mut valid_cfg = engine.otp_config();
        valid_cfg.default_ttl_secs = 240;
        valid_cfg.custom_rules = vec![
            crate::otp::CustomOtpRule {
                id: "case-insensitive".into(),
                name: "Case Insensitive Code".into(),
                pattern: r"(?i)code[:\s]+(\d{6})".into(),
                service_hint: Some("CorpSSO".into()),
                enabled: true,
            },
            crate::otp::CustomOtpRule {
                id: "named-group".into(),
                name: "Named Capture".into(),
                pattern: r"(?P<otp_code>\d{6})".into(),
                service_hint: Some("NamedSvc".into()),
                enabled: true,
            },
            crate::otp::CustomOtpRule {
                id: "dotted-named-group".into(),
                name: "Dotted Named Capture".into(),
                pattern: r"(?P<otp.code>\d{6})".into(),
                service_hint: Some("DottedSvc".into()),
                enabled: false,
            },
            crate::otp::CustomOtpRule {
                id: "char-diff".into(),
                name: "Set Difference".into(),
                pattern: r"[a--b](\d{6})".into(),
                service_hint: Some("DiffSvc".into()),
                enabled: false,
            },
        ];
        let saved = engine
            .set_otp_config(valid_cfg.clone())
            .expect("valid Rust regex custom rules must be accepted");
        assert_eq!(saved.custom_rules.len(), 4);
        let baseline_disk =
            std::fs::read_to_string(dir.path().join(OTP_CONFIG_FILENAME)).unwrap();
        assert!(baseline_disk.contains("Case Insensitive Code"));

        // 2. Reject invalid Rust regexes (including disabled rules, unsupported PCRE lookahead,
        //    invalid escape `\q`, backreference `\1`, invalid capture group names, empty/whitespace,
        //    and size-limit overflow) WITHOUT mutating in-memory `engine.otp_config()` or persisted
        //    `otp_config.json`.
        let padded = format!("{}a", " ".repeat(512));
        let invalid_cases = [
            ("padded-over-limit", padded.as_str(), true),
            ("bad-escape", r"OTP\q(\d{6})", true),
            ("lookahead", r"(?=123)\d{6}", true),
            ("backref", r"(\d{3})\1", true),
            ("hyphen-group", r"(?P<otp-code>\d{6})", true),
            ("leading-dot-group", r"(?P<.otp>\d{6})", true),
            ("empty", "", true),
            ("whitespace", "   \t ", true),
            ("unclosed-disabled", "[unclosed", false),
            ("size-limit", r"a{1000000}", true),
        ];
        for (rule_name, bad_pattern, enabled) in invalid_cases {
            let mut bad_cfg = saved.clone();
            bad_cfg.default_ttl_secs = 999; // sentinel change that MUST NOT persist
            bad_cfg.custom_rules.push(crate::otp::CustomOtpRule {
                id: rule_name.into(),
                name: rule_name.into(),
                pattern: bad_pattern.into(),
                service_hint: None,
                enabled,
            });
            let err = engine
                .set_otp_config(bad_cfg)
                .expect_err(&format!("must reject invalid regex {rule_name}: {bad_pattern}"));
            let msg = err.to_string();
            assert!(
                msg.contains(rule_name),
                "error should identify failing rule '{rule_name}', got: {msg}"
            );
            assert_eq!(
                engine.otp_config(),
                saved,
                "in-memory OTP config must stay unchanged after rejecting {rule_name}"
            );
            let disk_after =
                std::fs::read_to_string(dir.path().join(OTP_CONFIG_FILENAME)).unwrap();
            assert_eq!(
                disk_after, baseline_disk,
                "otp_config.json must stay unchanged after rejecting {rule_name}"
            );
        }

        // 3. Valid custom rule works end-to-end in `capture_otp` and `dismiss_otp(..., true)`
        //    still persists sender suppression cleanly alongside valid custom rules.
        let captured = engine
            .capture_otp(OtpCaptureInput {
                raw_text: "CODE: 618294".into(),
                title: None,
                sender: Some("CorpSSO".into()),
                app_id: None,
                app_name: Some("Mail".into()),
                channel: OtpChannel::Clipboard,
                received_at_ms: now_unix_ms(),
            })
            .await
            .unwrap()
            .expect("valid custom rule extracts OTP");
        assert_eq!(
            captured.otp_info.as_ref().unwrap().normalized_code,
            "618294"
        );
        assert!(engine.dismiss_otp(captured.id, true).await.unwrap());
        assert!(engine
            .otp_config()
            .suppressed_senders
            .iter()
            .any(|s| s.eq_ignore_ascii_case("CorpSSO")));

        engine.shutdown();
    }
}
