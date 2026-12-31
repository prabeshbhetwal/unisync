//! Direct P2P file & folder transfer manager
//! riding over UniSync's existing E2EE TLS 1.3 mTLS QUIC / Tailscale / Tier 3 `iroh` links.
//!
//! Architecture highlights:
//! - **Bounded streams:** transfers use 256 KiB chunks. Manifest and journal storage
//!   grow with the number of files.
//! - **Zero pre-send hashing delay:** enumerates file sizes via `metadata()` immediately,
//!   computes streaming BLAKE3-256 on the fly during transfer, and verifies cryptographically
//!   at EOF before atomically renaming `.unisync-part` into the collision-safe destination path.
//! - **Full directory trees & multi-file batches:** recursively walks folders and validates
//!   every relative path against path-traversal attacks.
//! - **Resume & instant cancellation:** supports per-file byte resume offsets and instant abort
//!   from either sender or receiver at any moment.

mod recovery;
pub(crate) use recovery::{FileRetryBudget, OutgoingFailureOutcome};
use crate::clock::now_unix_ms;
#[cfg(feature = "iroh-transport")]
use crate::iroh_transport::{read_iroh_message_within, write_iroh_message};
use crate::network::{read_wire_message_within, write_wire_message, NetworkError};
use crate::storage::{transfers::TransferJournal, StorageError};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Instant;
use tokio::fs::{self, File, OpenOptions};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{oneshot, Notify};
use unisync_protocol::{
    validate_relative_path, DeviceId, TransferFileEntry, TransferResumeOffset, WireMessage,
    STREAM_CHUNK_SIZE,
};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferDirection {
    Outgoing,
    Incoming,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferStatus {
    Offered,
    Transferring,
    Completed,
    Declined,
    Cancelled,
    Failed,
}

/// Live progress & metadata snapshot emitted to desktop/mobile/CLI UIs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferSnapshot {
    pub transfer_id: Uuid,
    pub direction: TransferDirection,
    pub peer_device_id: DeviceId,
    pub peer_device_name: String,
    pub entries: Vec<TransferFileEntry>,
    pub total_files: u32,
    pub completed_files: u32,
    pub total_bytes: u64,
    pub transferred_bytes: u64,
    pub bytes_per_sec: u64,
    pub eta_secs: Option<u64>,
    pub current_file: Option<String>,
    pub status: TransferStatus,
    pub note: Option<String>,
    pub save_dir: Option<PathBuf>,
    pub saved_paths: Vec<PathBuf>,
    pub error: Option<String>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

impl TransferSnapshot {
    pub fn is_terminal(&self) -> bool {
        matches!(
            self.status,
            TransferStatus::Completed
                | TransferStatus::Declined
                | TransferStatus::Cancelled
                | TransferStatus::Failed
        )
    }
}

/// QUIC stream priority for urgent control frames, live OTPs, Personal clips, offers & cancels.
/// Strictly preempts lower-priority lazy blob pulls and multi-MB bulk file transfers on the
/// same QUIC connection so large transfers never head-of-line block incoming arrivals.
pub(crate) const STREAM_PRIORITY_URGENT: i32 = 10;
pub(crate) const MAX_TRANSFER_BYTES: u64 = 128 * 1024 * 1024 * 1024;
pub(crate) const MAX_AUTO_ACCEPT_BYTES: u64 = 1024 * 1024 * 1024;
// The 16 MiB wire frame normally bounds manifests first. Keep a separate guard
// while gathering local paths, before the offer is encoded.
pub(crate) const MAX_TRANSFER_ENTRIES: usize = 400_000;
pub(crate) const TRANSFER_ENTRY_LIMIT_MESSAGE: &str =
    "A transfer supports up to 400,000 files and folders. Send this folder in smaller groups.";
pub(crate) const TRANSFER_SIZE_LIMIT_MESSAGE: &str =
    "A transfer supports up to 128 GiB. Send the files in smaller groups.";
const DISK_RESERVE_BYTES: u64 = 256 * 1024 * 1024;
const INCOMING_PART_RETENTION_MS: u64 = 7 * 24 * 60 * 60 * 1000;
const INCOMING_OFFER_RETENTION_MS: u64 = 20 * 60 * 1000;
const INCOMING_TOMBSTONE_RETENTION_MS: u64 = INCOMING_PART_RETENTION_MS;
pub(crate) const OUTGOING_OFFER_TTL_MS: u64 = 10 * 60 * 1000;
const MAX_EARLY_CANCEL_TOMBSTONES_PER_PEER: usize = 1024;

pub(crate) fn check_transfer_space(path: &Path, needed: u64) -> Result<(), String> {
    let available = fs2::available_space(path)
        .map_err(|_| "could not check the download folder's free space".to_owned())?;
    if available < needed.saturating_add(DISK_RESERVE_BYTES) {
        return Err("not enough free space in the download folder".into());
    }
    Ok(())
}

#[cfg(unix)]
fn transfer_volume(path: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;

    path.metadata().ok().map(|metadata| metadata.dev())
}

#[cfg(windows)]
fn transfer_volume(path: &Path) -> Option<u64> {
    use std::{
        mem::MaybeUninit,
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    };
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, GetFileInformationByHandle,
    };

    let directory = std::fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .ok()?;
    let mut info = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    // SAFETY: the open directory supplies a live handle, and the documented success return
    // means GetFileInformationByHandle initialized the output buffer.
    let serial = unsafe {
        if GetFileInformationByHandle(directory.as_raw_handle(), info.as_mut_ptr()) == 0 {
            return None;
        }
        info.assume_init().dwVolumeSerialNumber
    };
    (serial != 0).then_some(u64::from(serial))
}

#[cfg(not(any(unix, windows)))]
fn transfer_volume(_: &Path) -> Option<u64> {
    None
}

fn shares_transfer_volume(destination: Option<u64>, existing: Option<u64>) -> bool {
    // Keep the reservation if a volume could not be identified, as for some shares.
    destination
        .zip(existing)
        .is_none_or(|(left, right)| left == right)
}

pub(crate) fn requires_transfer_confirmation(entry: &TransferFileEntry) -> bool {
    if entry.is_dir {
        return entry.relative_path.to_ascii_lowercase().ends_with(".app");
    }
    entry.unix_mode.is_some_and(|mode| mode & 0o111 != 0)
        || Path::new(&entry.relative_path)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "exe"
                        | "msi"
                        | "msix"
                        | "msp"
                        | "com"
                        | "dll"
                        | "scr"
                        | "cpl"
                        | "bat"
                        | "cmd"
                        | "ps1"
                        | "vbs"
                        | "vbe"
                        | "js"
                        | "jse"
                        | "wsf"
                        | "wsh"
                        | "lnk"
                        | "url"
                        | "reg"
                        | "hta"
                        | "jar"
                        | "appimage"
                        | "apk"
                        | "pkg"
                        | "dmg"
                        | "deb"
                        | "rpm"
                        | "sh"
                        | "bash"
                        | "zsh"
                        | "command"
                        | "desktop"
                        | "py"
                )
            })
}

/// Maps each incoming component once so sibling collisions cannot merge two folders.
/// Wire file indices stay unchanged for acknowledgements and resume.
pub(crate) fn prepare_incoming_names(
    entries: &mut [TransferFileEntry],
    windows: bool,
) -> Result<Vec<String>, &'static str> {
    let mut paths = HashMap::new();
    for entry in entries.iter() {
        let path = entry.relative_path.as_str();
        if path.len() > 4096
            || path.contains(['\\', '\0'])
            || path.as_bytes().get(1) == Some(&b':')
            || path.split('/').count() > 64
            || path.split('/').any(|part| matches!(part, "" | "." | ".."))
            || paths.insert(path, entry.is_dir).is_some()
        {
            return Err("invalid relative path in file offer");
        }
    }
    let mut mapped = HashMap::<String, String>::new();
    let mut siblings = HashMap::<String, HashSet<String>>::new();
    let mut renamed = Vec::new();
    let mut sorted: Vec<_> = entries.iter().collect();
    sorted.sort_unstable_by(|a, b| a.relative_path.cmp(&b.relative_path));
    for entry in sorted {
        let original = entry.relative_path.as_str();
        let mut input = String::new();
        let mut output = String::new();
        for part in original.split('/') {
            if paths.get(input.as_str()) == Some(&false) {
                return Err("a file is listed as a parent folder");
            }
            let used = siblings.entry(input.clone()).or_default();
            let safe = if windows {
                windows_transfer_component(part)
            } else {
                part.to_owned()
            };
            if !input.is_empty() {
                input.push('/');
            }
            input.push_str(part);
            let name = mapped.entry(input.clone()).or_insert_with(|| {
                let name = if windows || cfg!(any(target_os = "macos", target_os = "ios")) {
                    disambiguate_root_name(&safe, paths.get(input.as_str()) != Some(&false), used)
                } else {
                    safe
                };
                if output.is_empty() {
                    name
                } else {
                    format!("{output}/{name}")
                }
            });
            output.clone_from(name);
        }
        validate_relative_path(&output)
            .map_err(|_| "could not use a filename in the file offer")?;
        if original != output && renamed.len() < 5 {
            let original = &original[..original.floor_char_boundary(256)];
            let output = &output[..output.floor_char_boundary(256)];
            renamed.push(format!("{original:?} → {output:?}"));
        }
    }
    for entry in entries {
        if let Some(path) = mapped.remove(&entry.relative_path) {
            entry.relative_path = path;
        }
    }
    Ok(renamed)
}

fn windows_transfer_component(name: &str) -> String {
    let mapped: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let mut name = mapped.trim_end_matches([' ', '.']).to_owned();
    let max_bytes = name.floor_char_boundary(240);
    name.truncate(max_bytes);
    name.truncate(name.trim_end_matches([' ', '.']).len());
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let number = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));
    if name.is_empty()
        || matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        || matches!(
            number,
            Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
        )
    {
        name.insert(0, '_');
    }
    name
}

pub(crate) fn append_transfer_note(
    note: Option<String>,
    label: &str,
    paths: &[String],
) -> Option<String> {
    if paths.is_empty() {
        return note;
    }
    let details = format!("{label}: {}", paths.join(", "));
    Some(match note {
        Some(note) if !note.is_empty() => format!("{note}\n{details}"),
        _ => details,
    })
}
/// QUIC stream priority for lazy clipboard attachment / blob chunk pulls.
pub(crate) const STREAM_PRIORITY_BLOB: i32 = -5;
/// QUIC stream priority for multi-MB direct file and Team blob bulk streams.
pub(crate) const STREAM_PRIORITY_BULK: i32 = -10;

const FILE_STREAM_IDLE: std::time::Duration = std::time::Duration::from_secs(30);

// A 256 KiB chunk can take longer than the idle interval on a slow connection.
// Reset the deadline only when bytes move. Control frames keep their own deadlines.
async fn write_file_bytes(
    writer: &mut (impl tokio::io::AsyncWrite + Unpin),
    mut bytes: &[u8],
) -> Result<(), NetworkError> {
    while !bytes.is_empty() {
        let n = tokio::time::timeout(FILE_STREAM_IDLE, writer.write(bytes))
            .await
            .map_err(|_| NetworkError::Quic("transfer stream idle timeout".into()))?
            .map_err(|e| NetworkError::Quic(e.to_string()))?;
        if n == 0 {
            return Err(NetworkError::Quic(
                "transfer stream closed during write".into(),
            ));
        }
        bytes = &bytes[n..];
    }
    Ok(())
}

async fn read_file_bytes(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
    mut bytes: &mut [u8],
) -> Result<(), NetworkError> {
    while !bytes.is_empty() {
        let n = tokio::time::timeout(FILE_STREAM_IDLE, reader.read(bytes))
            .await
            .map_err(|_| NetworkError::Quic("transfer stream idle timeout".into()))?
            .map_err(|e| NetworkError::Quic(e.to_string()))?;
        if n == 0 {
            return Err(NetworkError::Quic("incomplete transfer stream".into()));
        }
        bytes = &mut bytes[n..];
    }
    Ok(())
}

/// Unified send half over either direct LAN/Tailscale QUIC (`quinn`) or Tier 3 `iroh` QUIC.
pub enum PeerSendStream {
    Quic(quinn::SendStream),
    #[cfg(feature = "iroh-transport")]
    Iroh(iroh::endpoint::SendStream),
}

impl PeerSendStream {
    /// Sets the underlying QUIC/iroh stream scheduler priority (higher values preempt lower).
    pub fn set_priority(&self, priority: i32) {
        match self {
            Self::Quic(s) => {
                let _ = s.set_priority(priority);
            }
            #[cfg(feature = "iroh-transport")]
            Self::Iroh(s) => {
                let _ = s.set_priority(priority);
            }
        }
    }

    pub async fn write_all(&mut self, buf: &[u8]) -> Result<(), NetworkError> {
        match self {
            Self::Quic(s) => write_file_bytes(s, buf).await,
            #[cfg(feature = "iroh-transport")]
            Self::Iroh(s) => write_file_bytes(s, buf).await,
        }
    }

    pub async fn write_wire(&mut self, msg: &WireMessage) -> Result<(), NetworkError> {
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            match self {
                Self::Quic(s) => write_wire_message(s, msg).await,
                #[cfg(feature = "iroh-transport")]
                Self::Iroh(s) => write_iroh_message(s, msg).await,
            }
        })
        .await
        .map_err(|_| NetworkError::Quic("transfer stream idle timeout".into()))?
    }

    pub async fn finish(&mut self) {
        match self {
            Self::Quic(s) => {
                let _ = s.finish();
            }
            #[cfg(feature = "iroh-transport")]
            Self::Iroh(s) => {
                let _ = s.finish();
                let _ = tokio::time::timeout(std::time::Duration::from_secs(2), s.stopped()).await;
            }
        }
    }
}

/// Unified receive half over either direct LAN/Tailscale QUIC (`quinn`) or Tier 3 `iroh` QUIC.
pub enum PeerRecvStream {
    Quic(quinn::RecvStream),
    #[cfg(feature = "iroh-transport")]
    Iroh(iroh::endpoint::RecvStream),
}

impl PeerRecvStream {
    pub async fn read_exact(&mut self, buf: &mut [u8]) -> Result<(), NetworkError> {
        match self {
            Self::Quic(r) => read_file_bytes(r, buf).await,
            #[cfg(feature = "iroh-transport")]
            Self::Iroh(r) => read_file_bytes(r, buf).await,
        }
    }

    /// Reads a frame without the idle limit, for a reply that waits on a person. The caller
    /// sets its own deadline.
    pub(crate) async fn read_reply(&mut self) -> Result<Option<WireMessage>, NetworkError> {
        let max = unisync_protocol::MAX_FRAME_SIZE;
        match self {
            Self::Quic(r) => read_wire_message_within(r, max).await,
            #[cfg(feature = "iroh-transport")]
            Self::Iroh(r) => read_iroh_message_within(r, max).await,
        }
    }

    pub async fn read_wire(&mut self) -> Result<Option<WireMessage>, NetworkError> {
        self.read_wire_within(unisync_protocol::MAX_FRAME_SIZE).await
    }

    /// [`Self::read_wire`] with a lower frame limit, for peers that are not trusted yet.
    pub(crate) async fn read_wire_within(
        &mut self,
        max: usize,
    ) -> Result<Option<WireMessage>, NetworkError> {
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            match self {
                Self::Quic(r) => read_wire_message_within(r, max).await,
                #[cfg(feature = "iroh-transport")]
                Self::Iroh(r) => read_iroh_message_within(r, max).await,
            }
        })
        .await
        .map_err(|_| NetworkError::Quic("transfer stream idle timeout".into()))?
    }
}

/// Result returned when an outgoing transfer receives the peer's `FileTransferResponse`.
#[derive(Debug, Clone)]
pub struct OfferDecision {
    pub accepted: bool,
    pub reason: Option<String>,
    pub resume_offsets: Vec<TransferResumeOffset>,
}

/// A withdrawn offer ID must not be reused, even after the receiver acknowledges it.
#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Withdrawal {
    #[default]
    None,
    Pending,
    Confirmed,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct TransferRecord {
    pub snapshot: TransferSnapshot,
    scope: Option<unisync_protocol::CircleId>,
    pub finished_indices: std::collections::HashSet<u32>,
    pub local_sources: HashMap<u32, PathBuf>,
    /// Source clips for an explicit in-app share. Never sent to the receiver.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    source_items: Vec<Uuid>,
    source_stamps: HashMap<u32, SourceStamp>,
    pub completed_file_bytes: u64,
    // Generated by the receiver on acceptance, independent of the sender's ID.
    pub partial_key: Option<Uuid>,
    #[serde(default)]
    use_staging_dir: bool,
    pub sender_accepted: bool,
    installing: Option<InstallReceipt>,
    /// Set once the recipient confirms receipt of the offer or returns a decision,
    /// so reconnect/startup recovery never re-offers an already-seen transfer.
    #[serde(default)]
    pub offer_confirmed: bool,
    /// Timestamp anchoring the outgoing offer expiry window (reset only on manual retry).
    #[serde(default)]
    pub offer_started_at_ms: u64,
    #[serde(default)]
    pub withdrawal: Withdrawal,
    /// Original wire note sent in `FileTransferOffer`, excluding local skipped-item notices.
    #[serde(default)]
    offer_note: Option<String>,
    #[serde(default)]
    offer_note_recorded: bool,
    /// Hidden tombstone retained after an incoming transfer expires or is cleared so late
    /// re-offers with the same `transfer_id` cannot resurrect it.
    #[serde(default)]
    pub tombstone: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SourceStamp {
    size: u64,
    modified: std::time::SystemTime,
    #[cfg(unix)]
    inode: (u64, u64),
    #[cfg(windows)]
    created: u64,
}

impl SourceStamp {
    fn read(meta: &std::fs::Metadata) -> std::io::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        #[cfg(windows)]
        use std::os::windows::fs::MetadataExt;
        Ok(Self {
            size: meta.len(),
            modified: meta.modified()?,
            #[cfg(unix)]
            inode: (meta.dev(), meta.ino()),
            #[cfg(windows)]
            created: meta.creation_time(),
        })
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct InstallReceipt {
    index: u32,
    path: PathBuf,
    digest: [u8; 32],
}

pub(crate) struct TransferEntryState {
    record: TransferRecord,
    pub cancel_flag: Arc<AtomicBool>,
    pub cancel_notify: Arc<Notify>,
    pub peer_wake: Arc<Notify>,
    pub peer_ready_epoch: u64,
    pub pending_failure_save: bool,
    pub receive_lock: Arc<tokio::sync::Mutex<()>>,
    pub response_tx: Option<oneshot::Sender<OfferDecision>>,
    pub active_file_bytes: u64,
    destination_volume: Option<u64>,
    rate: TransferRate,
    last_file_snapshot: Instant,
    pub restart_worker: bool,
}

impl std::ops::Deref for TransferEntryState {
    type Target = TransferRecord;
    fn deref(&self) -> &Self::Target {
        &self.record
    }
}
impl std::ops::DerefMut for TransferEntryState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.record
    }
}

impl TransferEntryState {
    fn from_record(record: TransferRecord) -> Self {
        Self {
            cancel_flag: Arc::new(AtomicBool::new(
                record.tombstone
                    || matches!(
                        record.snapshot.status,
                        TransferStatus::Cancelled | TransferStatus::Declined
                    ),
            )),
            cancel_notify: Arc::new(Notify::new()),
            peer_wake: Arc::new(Notify::new()),
            peer_ready_epoch: 0,
            pending_failure_save: false,
            record,
            receive_lock: Default::default(),
            response_tx: None,
            active_file_bytes: 0,
            destination_volume: None,
            rate: TransferRate::default(),
            last_file_snapshot: Instant::now(),
            restart_worker: false,
        }
    }

    pub(crate) fn record_file_progress(&mut self, file_bytes: u64) {
        let moved = file_bytes.saturating_sub(self.active_file_bytes);
        self.active_file_bytes = file_bytes;
        self.snapshot.transferred_bytes = self
            .completed_file_bytes
            .saturating_add(file_bytes)
            .min(self.snapshot.total_bytes);
        let (bps, eta) = self.rate.sample(
            moved,
            self.snapshot
                .total_bytes
                .saturating_sub(self.snapshot.transferred_bytes),
        );
        self.snapshot.bytes_per_sec = bps;
        self.snapshot.eta_secs = eta;
    }
}

pub(crate) type CancelHandle = (Arc<AtomicBool>, Arc<Notify>);
pub(crate) type RecoveredTransferWorker = (
    TransferSnapshot,
    Arc<AtomicBool>,
    Arc<Notify>,
    oneshot::Receiver<OfferDecision>,
);

pub(crate) enum ExistingOfferAction {
    New,
    Ignore,
    Reply(Box<WireMessage>),
}

// An explicit response to an offer query from a receiver that retains terminal
// receipts. Older receivers close the stream for both missing and pending offers.
pub(crate) const MISSING_OFFER: &str = "offer_not_received";

pub(crate) enum ReofferPlan {
    Send {
        snapshot: Box<TransferSnapshot>,
        note: Option<String>,
    },
    NotNeeded,
    Abort {
        status: TransferStatus,
        reason: String,
    },
}

/// Thread-safe registry of active, pending, and recent direct file transfers.
pub struct FileTransferStore {
    journal: Option<TransferJournal>,
    stopped: AtomicBool,
    transfers: RwLock<HashMap<Uuid, TransferEntryState>>,
    auto_accept_from_circle: AtomicBool,
    default_download_dir: RwLock<PathBuf>,
}

impl FileTransferStore {
    pub fn new(default_download_dir: PathBuf, auto_accept_from_circle: bool) -> Self {
        Self {
            transfers: RwLock::new(HashMap::new()),
            journal: None,
            stopped: AtomicBool::new(false),
            auto_accept_from_circle: AtomicBool::new(auto_accept_from_circle),
            default_download_dir: RwLock::new(default_download_dir),
        }
    }

    pub fn auto_accept_from_circle(&self) -> bool {
        self.auto_accept_from_circle.load(Ordering::Relaxed)
    }

    pub fn default_download_dir(&self) -> PathBuf {
        self.default_download_dir.read().expect("dl dir").clone()
    }

    pub fn configure(&self, auto_accept_from_circle: bool, download_dir: Option<PathBuf>) {
        self.auto_accept_from_circle
            .store(auto_accept_from_circle, Ordering::Relaxed);
        if let Some(dir) = download_dir {
            *self.default_download_dir.write().expect("dl dir") = dir;
        }
    }

    pub fn list_snapshots(&self) -> Vec<TransferSnapshot> {
        let mut list: Vec<TransferSnapshot> = self
            .transfers
            .read()
            .expect("transfers lock")
            .values()
            .filter(|e| !e.tombstone && self.authorized(e))
            .map(|e| e.snapshot.clone())
            .collect();
        list.sort_by_key(|a| std::cmp::Reverse(a.created_at_ms));
        list
    }

    pub fn get_snapshot(&self, id: Uuid) -> Option<TransferSnapshot> {
        self.transfers
            .read()
            .expect("transfers lock")
            .get(&id)
            .filter(|e| !e.tombstone && self.authorized(e))
            .map(|e| e.snapshot.clone())
    }

    pub fn clear_finished(&self) -> Vec<Uuid> {
        self.prune_expired_incoming();
        let now = now_unix_ms();
        let mut to_discard = Vec::new();
        {
            self.transfers
                .write()
                .expect("transfers")
                .retain(|id, state| {
                    if state.tombstone {
                        if state.tombstone_expired(now)
                            && self
                                .journal
                                .as_ref()
                                .is_none_or(|j| j.forget(*id).is_ok())
                        {
                            return false;
                        }
                        return true;
                    }
                    if !state.snapshot.is_terminal() {
                        return true;
                    }
                    if state.snapshot.direction == TransferDirection::Incoming
                        && state.snapshot.status == TransferStatus::Failed
                        && state.partial_key.is_some()
                    {
                        return true;
                    }
                    if state.snapshot.direction == TransferDirection::Incoming
                        || state.withdrawal == Withdrawal::Pending
                    {
                        let tombstone = state.record.as_tombstone(
                            state.snapshot.status,
                            state.snapshot.error.clone(),
                            now,
                        );
                        if self.save(&tombstone).is_err() {
                            return true;
                        }
                        to_discard.push(state.record.clone());
                        state.record = tombstone;
                        state.restart_worker = false;
                        state.cancel_flag.store(true, Ordering::Release);
                        state.cancel_notify.notify_waiters();
                        return true;
                    }
                    if self
                        .journal
                        .as_ref()
                        .is_some_and(|j| j.forget(*id).is_err())
                    {
                        return true;
                    }
                    to_discard.push(state.record.clone());
                    false
                });
        }
        // Delete temporary `.unisync-part` files OUTSIDE the transfers write lock so
        // concurrent transfer progress/status updates and incoming offers never stall on disk I/O.
        to_discard.into_iter().map(|record| {
            record.discard_parts();
            record.snapshot.transfer_id
        }).collect()
    }

    fn insert(
        &self,
        snapshot: TransferSnapshot,
        mut local_sources: HashMap<u32, PathBuf>,
        response_tx: Option<oneshot::Sender<OfferDecision>>,
        offer_note: Option<Option<String>>,
        source_items: Vec<Uuid>,
    ) -> Result<Option<CancelHandle>, StorageError> {
        // Resolve filesystem canonical paths & source stamps OUTSIDE the write lock.
        let mut source_stamps = HashMap::new();
        for (index, path) in &mut local_sources {
            *path = path
                .canonicalize()
                .map_err(|e| StorageError::Corrupt(format!("transfer source: {e}")))?;
            let stamp = path
                .metadata()
                .and_then(|m| SourceStamp::read(&m))
                .map_err(|e| StorageError::Corrupt(format!("transfer source: {e}")))?;
            source_stamps.insert(*index, stamp);
        }
        let scope = self
            .journal
            .as_ref()
            .and_then(|j| j.scope(snapshot.peer_device_id));

        let mut map = self.transfers.write().expect("transfers");
        let transfer_id = snapshot.transfer_id;
        if map.contains_key(&transfer_id) {
            return Ok(None);
        }
        if snapshot.direction == TransferDirection::Incoming {
            let active_entries: usize = map
                .values()
                .filter(|state| {
                    !state.tombstone
                        && state.snapshot.direction == TransferDirection::Incoming
                        && !state.snapshot.is_terminal()
                })
                .map(|state| state.snapshot.entries.len())
                .sum();
            if active_entries.saturating_add(snapshot.entries.len()) > 5 * MAX_TRANSFER_ENTRIES {
                return Err(StorageError::Corrupt(
                    "too many active transfer entries".into(),
                ));
            }
        }
        if snapshot.direction == TransferDirection::Incoming
            && map
                .values()
                .filter(|state| {
                    !state.tombstone
                        && state.snapshot.direction == TransferDirection::Incoming
                        && state.snapshot.peer_device_id == snapshot.peer_device_id
                        && !state.snapshot.is_terminal()
                })
                .take(32)
                .count()
                >= 32
        {
            return Err(StorageError::Corrupt(
                "too many pending file offers from this device".into(),
            ));
        }
        let offer_started_at_ms = if snapshot.updated_at_ms != 0 {
            snapshot.updated_at_ms
        } else if snapshot.created_at_ms != 0 {
            snapshot.created_at_ms
        } else {
            now_unix_ms()
        };
        let (offer_note_recorded, offer_note) = match offer_note {
            Some(note) => (true, note),
            None => (false, None),
        };
        let record = TransferRecord {
            scope,
            snapshot,
            local_sources,
            source_items,
            source_stamps,
            finished_indices: Default::default(),
            partial_key: None,
            use_staging_dir: false,
            sender_accepted: false,
            installing: None,
            completed_file_bytes: 0,
            offer_confirmed: false,
            offer_started_at_ms,
            withdrawal: Withdrawal::None,
            offer_note,
            offer_note_recorded,
            tombstone: false,
        };
        self.save(&record)?;
        let mut state = TransferEntryState::from_record(record);
        state.response_tx = response_tx;
        let handle = (state.cancel_flag.clone(), state.cancel_notify.clone());
        map.insert(transfer_id, state);
        Ok(Some(handle))
    }

    #[cfg(test)]
    pub(crate) fn insert_outgoing(
        &self,
        snapshot: TransferSnapshot,
        sources: HashMap<u32, PathBuf>,
        tx: oneshot::Sender<OfferDecision>,
    ) -> Result<(Arc<AtomicBool>, Arc<Notify>), StorageError> {
        self.insert(snapshot, sources, Some(tx), None, vec![])?
            .ok_or_else(|| StorageError::Corrupt("duplicate transfer ID".into()))
    }

    pub(crate) fn insert_outgoing_offer(
        &self,
        snapshot: TransferSnapshot,
        sources: HashMap<u32, PathBuf>,
        tx: oneshot::Sender<OfferDecision>,
        offer_note: Option<String>,
        source_items: Vec<Uuid>,
    ) -> Result<(Arc<AtomicBool>, Arc<Notify>), StorageError> {
        self.insert(snapshot, sources, Some(tx), Some(offer_note), source_items)?
            .ok_or_else(|| StorageError::Corrupt("duplicate transfer ID".into()))
    }

    pub(crate) fn source_items(&self, id: Uuid) -> Option<Vec<Uuid>> {
        let transfers = self.transfers.read().expect("transfers");
        let entry = transfers.get(&id)?;
        (!entry.tombstone && self.authorized(entry)).then(|| entry.source_items.clone())
    }

    pub(crate) fn insert_incoming(&self, snapshot: TransferSnapshot) -> Result<bool, StorageError> {
        Ok(self.insert(snapshot, HashMap::new(), None, None, vec![])?.is_some())
    }

    pub(crate) fn deliver_offer_response(&self, id: Uuid, decision: OfferDecision) -> bool {
        let mut map = self.transfers.write().expect("transfers lock");
        if let Some(entry) = map.get_mut(&id).filter(|entry| !entry.tombstone) {
            if let Some(tx) = entry.response_tx.take() {
                let _ = tx.send(decision);
                return true;
            }
        }
        false
    }

    pub(crate) fn receive_lock(
        &self,
        id: Uuid,
        peer: DeviceId,
    ) -> Option<Arc<tokio::sync::Mutex<()>>> {
        let map = self.transfers.read().expect("transfers lock");
        let entry = map.get(&id)?;
        (!entry.tombstone
            && self.authorized(entry)
            && entry.snapshot.peer_device_id == peer
            && entry.snapshot.direction == TransferDirection::Incoming)
            .then(|| entry.receive_lock.clone())
    }

    pub(crate) fn file_finished(&self, id: Uuid, index: u32) -> bool {
        self.transfers
            .read()
            .expect("transfers lock")
            .get(&id)
            .is_some_and(|e| e.finished_indices.contains(&index))
    }

    pub(crate) fn cancel_flag(&self, id: Uuid) -> Option<Arc<AtomicBool>> {
        self.transfers
            .read()
            .expect("transfers lock")
            .get(&id)
            .map(|e| e.cancel_flag.clone())
    }

    pub(crate) fn cancel_notify(&self, id: Uuid) -> Option<Arc<Notify>> {
        self.transfers
            .read()
            .expect("transfers lock")
            .get(&id)
            .map(|e| e.cancel_notify.clone())
    }

    pub(crate) fn mark_cancelled(
        &self,
        id: Uuid,
        reason: Option<String>,
        local: bool,
    ) -> Option<(DeviceId, TransferSnapshot)> {
        let (peer_id, snapshot, record_to_discard) = {
            let mut map = self.transfers.write().expect("transfers lock");
            let entry = map.get_mut(&id)?;
            if entry.tombstone || !self.authorized(entry) {
                return None;
            }
            let mut next = entry.record.clone();
            if !matches!(
                next.snapshot.status,
                TransferStatus::Completed | TransferStatus::Declined
            ) {
                next.snapshot.status = TransferStatus::Cancelled;
                if local {
                    next.withdrawal = Withdrawal::Pending;
                }
                next.snapshot.error = reason.clone();
                next.snapshot.bytes_per_sec = 0;
                next.snapshot.eta_secs = None;
                next.snapshot.updated_at_ms = now_unix_ms();
            }
            if let Err(e) = self.save(&next) {
                tracing::warn!("cancel transfer: {e}");
                return None;
            }
            entry.record = next;
            entry.restart_worker = false;
            entry.cancel_flag.store(true, Ordering::Release);
            entry.cancel_notify.notify_waiters();
            if let Some(tx) = entry.response_tx.take() {
                let _ = tx.send(OfferDecision {
                    accepted: false,
                    reason,
                    resume_offsets: Vec::new(),
                });
            }
            (
                entry.snapshot.peer_device_id,
                entry.snapshot.clone(),
                entry.record.clone(),
            )
        };
        record_to_discard.discard_parts();
        Some((peer_id, snapshot))
    }

    pub(crate) fn update_state<F>(&self, id: Uuid, mut f: F) -> Option<TransferSnapshot>
    where
        F: FnMut(&mut TransferEntryState),
    {
        let mut map = self.transfers.write().expect("transfers lock");
        let entry = map.get_mut(&id)?;
        if entry.tombstone || !self.authorized(entry) || entry.cancel_flag.load(Ordering::Acquire) {
            return None;
        }
        let previous = entry.record.clone();
        f(entry);
        entry.snapshot.updated_at_ms = now_unix_ms();
        if let Err(e) = self.save(&entry.record) {
            entry.record = previous;
            tracing::warn!("could not commit transfer state: {e}");
            return None;
        }
        Some(entry.snapshot.clone())
    }

    pub(crate) fn progress_if(
        &self,
        id: Uuid,
        snapshot: bool,
        f: impl FnOnce(&mut TransferEntryState),
    ) -> Option<TransferSnapshot> {
        let mut map = self.transfers.write().expect("transfers");
        let entry = map.get_mut(&id)?;
        if entry.tombstone || !self.authorized(entry) || entry.cancel_flag.load(Ordering::Acquire) {
            return None;
        }
        f(entry);
        entry.snapshot.updated_at_ms = now_unix_ms();
        snapshot.then(|| entry.snapshot.clone())
    }
}

/// Disambiguates colliding top-level filenames or folder names case-insensitively
/// (e.g., `/a/report.pdf` and `/b/report.pdf` become `report.pdf` and `report (2).pdf`).
pub(crate) fn disambiguate_root_name(
    base: &str,
    is_dir: bool,
    used_lower: &mut HashSet<String>,
) -> String {
    if used_lower.insert(base.to_lowercase()) {
        return base.to_string();
    }
    let (stem, ext) = if is_dir {
        (base, None)
    } else {
        collision_file_parts(base)
    };
    for n in 2u32..10_000 {
        let candidate = match &ext {
            Some(e) => format!("{stem} ({n}).{e}"),
            None => format!("{stem} ({n})"),
        };
        if used_lower.insert(candidate.to_lowercase()) {
            return candidate;
        }
    }
    let fallback = format!("{stem}-{}", Uuid::now_v7());
    used_lower.insert(fallback.to_lowercase());
    fallback
}

fn collision_file_parts(name: &str) -> (&str, Option<&str>) {
    let Some((stem, ext)) = name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()) else {
        return (name, None);
    };
    if stem.len() > 4
        && stem
            .get(stem.len() - 4..)
            .is_some_and(|ext| ext.eq_ignore_ascii_case(".tar"))
        && matches!(
            ext.to_ascii_lowercase().as_str(),
            "gz" | "bz2" | "xz" | "zst" | "lz4" | "z"
        )
    {
        let split = stem.len() - 4;
        return (&name[..split], Some(&name[split + 1..]));
    }
    (stem, Some(ext))
}

/// Recursively collects files and folders into validated entries without reading file contents.
pub fn collect_transfer_entries(
    paths: &[PathBuf],
) -> std::io::Result<(Vec<TransferFileEntry>, HashMap<u32, PathBuf>, u64)> {
    let manifest = collect_transfer_manifest(paths)?;
    Ok((manifest.entries, manifest.sources, manifest.total_bytes))
}

#[derive(Default)]
pub(crate) struct CollectedTransfer {
    pub entries: Vec<TransferFileEntry>,
    pub sources: HashMap<u32, PathBuf>,
    pub total_bytes: u64,
    pub skipped: Vec<String>,
    pub skipped_count: usize,
}

impl CollectedTransfer {
    fn skip(&mut self, path: &str, reason: &str) {
        self.skipped_count += 1;
        if self.skipped.len() < 5 {
            let end = path.floor_char_boundary(256);
            self.skipped.push(format!("{:?} ({reason})", &path[..end]));
        }
    }

    fn walk(
        &mut self,
        path: &Path,
        relative: &str,
        meta: &std::fs::Metadata,
    ) -> std::io::Result<()> {
        if relative.len() > 4096
            || relative.split('/').count() > 64
            || validate_relative_path(relative).is_err()
        {
            self.skip(relative, "unsupported name");
            return Ok(());
        }
        if !meta.is_dir() && !meta.is_file() {
            self.skip(relative, "not a regular file or directory");
            return Ok(());
        }
        let children = if meta.is_dir() {
            match std::fs::read_dir(path) {
                Ok(children) => Some(children),
                Err(_) => {
                    self.skip(relative, "folder could not be read");
                    return Ok(());
                }
            }
        } else {
            if std::fs::File::open(path).is_err() {
                self.skip(relative, "file could not be read");
                return Ok(());
            }
            None
        };
        if self.entries.len() >= MAX_TRANSFER_ENTRIES {
            return Err(std::io::Error::other(TRANSFER_ENTRY_LIMIT_MESSAGE));
        }
        let index = self.entries.len() as u32;
        let size_bytes = if meta.is_dir() { 0 } else { meta.len() };
        self.total_bytes = self.total_bytes.saturating_add(size_bytes);
        if self.total_bytes > MAX_TRANSFER_BYTES {
            return Err(std::io::Error::other(TRANSFER_SIZE_LIMIT_MESSAGE));
        }
        self.entries.push(TransferFileEntry {
            file_index: index,
            relative_path: relative.into(),
            size_bytes,
            is_dir: meta.is_dir(),
            mime_type: meta.is_file().then(|| guess_mime_from_path(path)).flatten(),
            unix_mode: meta.is_file().then(|| file_unix_mode(meta)).flatten(),
        });
        if let Some(children) = children {
            let mut paths = Vec::new();
            for child in children {
                match child {
                    Ok(child) => {
                        if paths.len() >= MAX_TRANSFER_ENTRIES {
                            return Err(std::io::Error::other(TRANSFER_ENTRY_LIMIT_MESSAGE));
                        }
                        paths.push(child);
                    }
                    Err(_) => self.skip(relative, "could not list a folder entry"),
                }
            }
            paths.sort_unstable_by_key(std::fs::DirEntry::file_name);
            for child in paths {
                let name = child.file_name();
                let name_display = format!("{relative}/{}", name.to_string_lossy());
                if name.to_str().is_none() {
                    self.skip(&name_display, "filename is not valid Unicode");
                    continue;
                }
                match std::fs::symlink_metadata(child.path()) {
                    Ok(meta) => self.walk(&child.path(), &name_display, &meta)?,
                    Err(_) => self.skip(&name_display, "item could not be read"),
                }
            }
        } else {
            self.sources.insert(index, path.to_path_buf());
        }
        Ok(())
    }
}

pub(crate) fn collect_transfer_manifest(paths: &[PathBuf]) -> std::io::Result<CollectedTransfer> {
    let mut manifest = CollectedTransfer::default();
    let mut used_roots = HashSet::new();

    for root_path in paths {
        let fallback = format!("item-{}", manifest.entries.len());
        let name = match root_path.file_name().map(|name| name.to_str()) {
            Some(Some(name)) => name,
            None => fallback.as_str(),
            Some(None) => {
                manifest.skip("selected item", "filename is not valid Unicode");
                continue;
            }
        };
        match std::fs::symlink_metadata(root_path) {
            Ok(meta) => {
                let name = disambiguate_root_name(name, meta.is_dir(), &mut used_roots);
                manifest.walk(root_path, &name, &meta)?;
            }
            Err(_) => manifest.skip(name, "item could not be read"),
        }
    }
    Ok(manifest)
}

/// Resolves a collision-safe destination file path inside `save_dir` for a validated `relative_path`.
pub fn resolve_collision_safe_path(
    save_dir: &Path,
    relative_path: &str,
) -> Result<PathBuf, String> {
    validate_relative_path(relative_path)?;
    let mut candidate = save_dir.to_path_buf();
    for seg in relative_path.split('/') {
        candidate.push(seg);
    }
    if !candidate.exists() {
        return Ok(candidate);
    }
    let parent = candidate
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| save_dir.to_path_buf());
    let name = relative_path.rsplit('/').next().unwrap_or("file");
    let (stem, ext) = collision_file_parts(name);

    for n in 2u32..10_000 {
        let name = match &ext {
            Some(e) => format!("{stem} ({n}).{e}"),
            None => format!("{stem} ({n})"),
        };
        let next = parent.join(name);
        if !next.exists() {
            return Ok(next);
        }
    }
    Ok(parent.join(format!("{stem}-{}", Uuid::now_v7())))
}

pub(crate) struct StreamOpenParams<'a> {
    pub transfer_id: Uuid,
    pub file_index: u32,
    pub local_path: &'a Path,
    pub start_offset: u64,
    pub resume_ready: bool,
    pub cancel_flag: &'a AtomicBool,
    pub cancel_notify: Option<&'a Notify>,
}

pub(crate) async fn wait_cancelled(cancel_flag: &AtomicBool, cancel_notify: Option<&Notify>) {
    if cancel_flag.load(Ordering::Acquire) {
        return;
    }
    match cancel_notify {
        Some(notify) => loop {
            let notified = notify.notified();
            tokio::pin!(notified);
            // Register the waiter BEFORE re-checking `cancel_flag` so a concurrent
            // `cancel_flag.store(true); notify.notify_waiters();` can never be missed.
            notified.as_mut().enable();
            if cancel_flag.load(Ordering::Acquire) {
                return;
            }
            notified.await;
            if cancel_flag.load(Ordering::Acquire) {
                return;
            }
        },
        None => std::future::pending::<()>().await,
    }
}

/// Streams a single local file of ANY size over a dedicated QUIC/iroh bidirectional stream
/// in 256 KiB chunks with on-the-fly BLAKE3 hashing, live progress callback, and instant cancel.
#[allow(clippy::too_many_arguments)]
#[cfg(test)]
pub(crate) async fn stream_send_file<F>(
    send: &mut PeerSendStream,
    recv: &mut PeerRecvStream,
    transfer_id: Uuid,
    file_index: u32,
    local_path: &Path,
    start_offset: u64,
    cancel_flag: &AtomicBool,
    mut on_chunk_sent: F,
) -> Result<(), String>
where
    F: FnMut(u64),
{
    let file = File::open(local_path)
        .await
        .map_err(|e| format!("failed opening {}: {e}", local_path.display()))?;
    stream_open_file(
        send,
        recv,
        file,
        StreamOpenParams {
            transfer_id,
            file_index,
            local_path,
            start_offset,
            resume_ready: false,
            cancel_flag,
            cancel_notify: None,
        },
        &mut on_chunk_sent,
    )
    .await
}

pub(crate) async fn stream_open_file<F: FnMut(u64)>(
    send: &mut PeerSendStream,
    recv: &mut PeerRecvStream,
    mut file: File,
    params: StreamOpenParams<'_>,
    mut on_chunk_sent: F,
) -> Result<(), String> {
    let StreamOpenParams {
        transfer_id,
        file_index,
        local_path,
        start_offset,
        resume_ready,
        cancel_flag,
        cancel_notify,
    } = params;

    let total_size = file
        .metadata()
        .await
        .map_err(|e| format!("failed stat {}: {e}", local_path.display()))?
        .len();

    let offset = start_offset.min(total_size);
    let remaining = total_size.saturating_sub(offset);

    // The receiver starts its stream idle timer after it sees the opening frame.
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; STREAM_CHUNK_SIZE];
    hash_prefix(&mut file, offset, &mut hasher, &mut buf, cancel_flag, None).await?;

    let wait_for_resume_ready = resume_ready && offset > 0;
    let open_msg = WireMessage::FileTransferStreamOpen {
        transfer_id,
        file_index,
        start_offset: offset,
        expected_remaining_bytes: remaining,
        wait_for_resume_ready,
    };
    tokio::select! {
        biased;
        _ = wait_cancelled(cancel_flag, cancel_notify) => return Err("transfer cancelled".into()),
        res = send.write_wire(&open_msg) => res.map_err(|e| e.to_string())?,
    }
    // Lower bulk file data priority below urgent OTPs/clips/offers on the shared QUIC link.
    send.set_priority(STREAM_PRIORITY_BULK);

    if wait_for_resume_ready {
        let mut previous = 0;
        loop {
            if cancel_flag.load(Ordering::Acquire) {
                return Err("transfer cancelled".into());
            }
            let reply = tokio::select! {
                biased;
                _ = wait_cancelled(cancel_flag, cancel_notify) => return Err("transfer cancelled".into()),
                res = recv.read_wire() => res.map_err(|e| e.to_string())?,
            };
            match reply {
                Some(WireMessage::FileTransferResumeReady {
                    transfer_id: id,
                    file_index: index,
                    verified_bytes,
                    ready,
                }) if id == transfer_id
                    && index == file_index
                    && verified_bytes > previous
                    && verified_bytes <= offset
                    && ready == (verified_bytes == offset) =>
                {
                    if ready {
                        break;
                    }
                    previous = verified_bytes;
                }
                Some(WireMessage::FileTransferAck {
                    ok: false, error, ..
                }) => {
                    return Err(
                        error.unwrap_or_else(|| "receiver rejected the resume prefix".into())
                    );
                }
                _ => return Err("invalid file resume progress".into()),
            }
        }
    }
    let mut sent_for_file = offset;

    loop {
        if cancel_flag.load(Ordering::Acquire) {
            return Err("transfer cancelled".into());
        }
        let n = file.read(&mut buf).await.map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        let len_be = (n as u32).to_be_bytes();
        tokio::select! {
            biased;
            _ = wait_cancelled(cancel_flag, cancel_notify) => return Err("transfer cancelled".into()),
            res = async {
                send.write_all(&len_be).await?;
                send.write_all(&buf[..n]).await
            } => res.map_err(|e| e.to_string())?,
        }
        sent_for_file += n as u64;
        on_chunk_sent(sent_for_file);
    }

    // Stream end sentinel (`0u32`) + trailing BLAKE3 digest frame
    let blake3_hash = *hasher.finalize().as_bytes();
    let complete_msg = WireMessage::FileTransferFileComplete {
        transfer_id,
        file_index,
        blake3_hash,
        full_file_hash: true,
    };
    tokio::select! {
        biased;
        _ = wait_cancelled(cancel_flag, cancel_notify) => return Err("transfer cancelled".into()),
        res = async {
            send.write_all(&0u32.to_be_bytes()).await?;
            send.write_wire(&complete_msg).await
        } => res.map_err(|e| e.to_string())?,
    }
    send.finish().await;

    // Wait for receiver's verified BLAKE3 ACK on the same bidirectional stream
    let ack = tokio::select! {
        biased;
        _ = wait_cancelled(cancel_flag, cancel_notify) => return Err("transfer cancelled".into()),
        res = recv.read_wire() => res.map_err(|e| e.to_string())?,
    };
    match ack {
        Some(WireMessage::FileTransferAck {
            transfer_id: id,
            file_index: Some(index),
            ok: true,
            ..
        }) if id == transfer_id && index == file_index => Ok(()),
        Some(WireMessage::FileTransferAck {
            ok: false, error, ..
        }) => Err(error.unwrap_or_else(|| "receiver rejected streamed file".into())),
        _ => Err("missing FileTransferAck from receiver".into()),
    }
}

struct ResumeProgress<'a> {
    send: &'a mut PeerSendStream,
    transfer_id: Uuid,
    file_index: u32,
}

impl ResumeProgress<'_> {
    async fn report(&mut self, verified_bytes: u64, ready: bool) -> Result<(), String> {
        self.send
            .write_wire(&WireMessage::FileTransferResumeReady {
                transfer_id: self.transfer_id,
                file_index: self.file_index,
                verified_bytes,
                ready,
            })
            .await
            .map_err(|error| error.to_string())
    }
}

async fn hash_prefix(
    file: &mut File,
    mut length: u64,
    hash: &mut blake3::Hasher,
    buf: &mut [u8],
    cancel_flag: &AtomicBool,
    mut progress: Option<ResumeProgress<'_>>,
) -> Result<(), String> {
    let total = length;
    let mut last_report = tokio::time::Instant::now();
    while length > 0 {
        if cancel_flag.load(Ordering::Relaxed) {
            return Err("transfer cancelled".into());
        }
        let n = length.min(buf.len() as u64) as usize;
        file.read_exact(&mut buf[..n])
            .await
            .map_err(|e| e.to_string())?;
        hash.update(&buf[..n]);
        length -= n as u64;
        if length > 0 && last_report.elapsed() >= std::time::Duration::from_secs(10) {
            if let Some(progress) = progress.as_mut() {
                progress.report(total - length, false).await?;
                last_report = tokio::time::Instant::now();
            }
        }
    }
    if let Some(progress) = progress.as_mut() {
        progress.report(total, true).await?;
    }
    Ok(())
}

pub(crate) struct ReceivePartParams<'a> {
    pub transfer_id: Uuid,
    pub file_index: u32,
    pub relative_path: &'a str,
    pub part_path: &'a Path,
    pub start_offset: u64,
    pub expected_remaining_bytes: u64,
    pub unix_mode: Option<u32>,
    pub cancel_flag: &'a AtomicBool,
    pub cancel_notify: Option<&'a Notify>,
    pub wait_for_resume_ready: bool,
}

/// Strips execute, setuid/setgid/sticky, and group/world write bits from received file permissions.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn sanitize_received_unix_mode(mode: u32) -> u32 {
    (mode & 0o644) | 0o600
}

/// Receives a single file of ANY size from a dedicated QUIC/iroh bidirectional stream directly
/// to disk in constant RAM, verifies its streaming BLAKE3-256 digest, atomically commits it to
/// its collision-safe final path, and sends `FileTransferAck`.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn ack_file(send: &mut PeerSendStream, transfer_id: Uuid, file_index: u32) {
    let _ = send
        .write_wire(&WireMessage::FileTransferAck {
            transfer_id,
            file_index: Some(file_index),
            ok: true,
            error: None,
        })
        .await;
    send.finish().await;
}

pub(crate) async fn nack_file(
    send: &mut PeerSendStream,
    transfer_id: Uuid,
    file_index: u32,
    error: String,
) {
    let _ = send
        .write_wire(&WireMessage::FileTransferAck {
            transfer_id,
            file_index: Some(file_index),
            ok: false,
            error: Some(error),
        })
        .await;
    send.finish().await;
}

pub(crate) async fn receive_file_part<F: FnMut(u64)>(
    send: &mut PeerSendStream,
    recv: &mut PeerRecvStream,
    params: ReceivePartParams<'_>,
    mut on_chunk_recv: F,
) -> Result<[u8; 32], String> {
    let ReceivePartParams {
        transfer_id,
        file_index,
        relative_path,
        part_path,
        start_offset,
        expected_remaining_bytes,
        unix_mode,
        cancel_flag,
        cancel_notify,
        wait_for_resume_ready,
    } = params;

    if cancel_flag.load(Ordering::Acquire) {
        return Err("transfer cancelled".into());
    }
    if let Some(parent) = part_path.parent() {
        fs::create_dir_all(parent)
            .await
            .map_err(|e| e.to_string())?;
    }
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; STREAM_CHUNK_SIZE];
    let mut file = if start_offset > 0 {
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(part_path)
            .await
            .map_err(|e| e.to_string())?;
        if file.metadata().await.map_err(|e| e.to_string())?.len() != start_offset {
            return Err("resume prefix length changed".into());
        }
        let progress = wait_for_resume_ready.then_some(ResumeProgress {
            send,
            transfer_id,
            file_index,
        });
        hash_prefix(
            &mut file,
            start_offset,
            &mut hasher,
            &mut buf,
            cancel_flag,
            progress,
        )
        .await?;
        file
    } else {
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        options.mode(0o600);
        options.open(part_path).await.map_err(|e| e.to_string())?
    };
    let mut received_in_stream = 0u64;

    let recv_res: Result<[u8; 32], String> = async {
        loop {
            if cancel_flag.load(Ordering::Acquire) {
                return Err("transfer cancelled".into());
            }
            let mut len_buf = [0u8; 4];
            tokio::select! {
                biased;
                _ = wait_cancelled(cancel_flag, cancel_notify) => return Err("transfer cancelled".into()),
                res = recv.read_exact(&mut len_buf) => {
                    res.map_err(|e| format!("stream read header failed: {e}"))?;
                }
            }
            let chunk_len = u32::from_be_bytes(len_buf) as usize;
            if chunk_len == 0 {
                break;
            }
            if chunk_len > STREAM_CHUNK_SIZE
                || chunk_len as u64 > expected_remaining_bytes - received_in_stream
            {
                return Err(format!("chunk too large: {chunk_len}"));
            }
            if buf.len() < chunk_len {
                buf.resize(chunk_len, 0);
            }
            tokio::select! {
                biased;
                _ = wait_cancelled(cancel_flag, cancel_notify) => return Err("transfer cancelled".into()),
                res = recv.read_exact(&mut buf[..chunk_len]) => {
                    res.map_err(|e| format!("stream read payload failed: {e}"))?;
                }
            }
            hasher.update(&buf[..chunk_len]);
            file.write_all(&buf[..chunk_len])
                .await
                .map_err(|e| format!("disk write failed: {e}"))?;
            received_in_stream += chunk_len as u64;
            on_chunk_recv(start_offset + received_in_stream);
        }

        file.flush().await.map_err(|e| e.to_string())?;
        file.sync_all().await.map_err(|e| e.to_string())?;

        if received_in_stream != expected_remaining_bytes {
            return Err(format!(
                "size mismatch: expected {expected_remaining_bytes} bytes, received {received_in_stream}"
            ));
        }

        let trailing = tokio::select! {
            biased;
            _ = wait_cancelled(cancel_flag, cancel_notify) => return Err("transfer cancelled".into()),
            res = recv.read_wire() => res.map_err(|e| e.to_string())?,
        };
        match trailing {
            Some(WireMessage::FileTransferFileComplete {
                transfer_id: tid,
                file_index: fidx,
                blake3_hash,
                full_file_hash: true,
            }) if tid == transfer_id && fidx == file_index => Ok(blake3_hash),
            _ => Err("missing or mismatched FileTransferFileComplete".into()),
        }
    }
    .await;

    drop(file);

    let expected_hash = match recv_res {
        Ok(h) => h,
        Err(err) => {
            nack_file(send, transfer_id, file_index, err.clone()).await;
            return Err(err);
        }
    };

    let actual_hash = *hasher.finalize().as_bytes();
    if actual_hash != expected_hash {
        let _ = fs::remove_file(part_path).await;
        let err = format!(
            "BLAKE3 integrity verification failed for {relative_path} (expected {}, got {})",
            hex::encode(expected_hash),
            hex::encode(actual_hash)
        );
        nack_file(send, transfer_id, file_index, err.clone()).await;
        return Err(err);
    }

    #[cfg(unix)]
    if let Some(mode) = unix_mode {
        use std::os::unix::fs::PermissionsExt;
        let safe_mode = sanitize_received_unix_mode(mode);
        let _ = std::fs::set_permissions(part_path, std::fs::Permissions::from_mode(safe_mode));
    }
    #[cfg(not(unix))]
    let _ = unix_mode;

    Ok(actual_hash)
}

/// Computes the average speed and ETA for bytes transferred since `started_at`.
pub fn compute_speed_and_eta(
    transferred: u64,
    total: u64,
    started_at: Instant,
) -> (u64, Option<u64>) {
    let elapsed_ms = started_at.elapsed().as_millis().max(1) as u64;
    let bytes_per_sec = transferred.saturating_mul(1000) / elapsed_ms;
    let remaining = total.saturating_sub(transferred);
    let eta = if bytes_per_sec > 0 && remaining > 0 {
        Some(remaining.div_ceil(bytes_per_sec))
    } else if remaining == 0 {
        Some(0)
    } else {
        None
    };
    (bytes_per_sec, eta)
}

/// Recent throughput across a transfer's streams. Resume offsets never enter the sample window.
#[derive(Default)]
struct TransferRate {
    samples: VecDeque<(Instant, u64)>,
    transferred: u64,
}

impl TransferRate {
    fn sample(&mut self, moved: u64, remaining: u64) -> (u64, Option<u64>) {
        let now = Instant::now();
        if self
            .samples
            .back()
            .is_some_and(|(time, _)| now.duration_since(*time).as_secs() >= 3)
        {
            self.samples.clear();
        }
        while self.samples.len() > 1
            && self
                .samples
                .get(1)
                .is_some_and(|(time, _)| now.duration_since(*time).as_secs() >= 3)
        {
            self.samples.pop_front();
        }
        let (started, baseline) = *self.samples.front().unwrap_or(&(now, self.transferred));
        self.transferred = self.transferred.saturating_add(moved);
        if self
            .samples
            .back()
            .is_none_or(|(previous, _)| now.duration_since(*previous).as_millis() >= 120)
        {
            self.samples.push_back((now, self.transferred));
        }
        let delta = self.transferred.saturating_sub(baseline);
        compute_speed_and_eta(delta, delta.saturating_add(remaining), started)
    }
}

fn guess_mime_from_path(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "tar" => "application/x-tar",
        "gz" => "application/gzip",
        "txt" | "md" => "text/plain",
        "json" => "application/json",
        "apk" => "application/vnd.android.package-archive",
        "dmg" => "application/x-apple-diskimage",
        "exe" => "application/vnd.microsoft.portable-executable",
        _ => "application/octet-stream",
    };
    Some(mime.to_string())
}

#[cfg(unix)]
fn file_unix_mode(meta: &std::fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    Some(meta.permissions().mode() & 0o777)
}

#[cfg(not(unix))]
fn file_unix_mode(_meta: &std::fs::Metadata) -> Option<u32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn file_stream_progress_resets_both_idle_deadlines() {
        let piece = STREAM_CHUNK_SIZE / 8;
        let (mut local, mut remote) = tokio::io::duplex(piece);
        let (mut reader, mut writer) = tokio::io::split(&mut local);
        let source: Vec<_> = (0..STREAM_CHUNK_SIZE).map(|i| (i % 251) as u8).collect();
        let mut received = vec![0; source.len()];
        let echo = async {
            let mut buffer = vec![0; piece];
            for _ in 0..8 {
                tokio::time::sleep(FILE_STREAM_IDLE / 4).await;
                remote.read_exact(&mut buffer).await.unwrap();
                remote.write_all(&buffer).await.unwrap();
            }
        };
        let started = tokio::time::Instant::now();
        let (sent, read, ()) = tokio::join!(
            write_file_bytes(&mut writer, &source),
            read_file_bytes(&mut reader, &mut received),
            echo,
        );
        sent.unwrap();
        read.unwrap();
        assert!(started.elapsed() > FILE_STREAM_IDLE);
        assert!(received == source);
    }

    #[tokio::test(start_paused = true)]
    async fn file_stream_stalls_still_time_out_and_eof_is_immediate() {
        let (mut local, mut remote) = tokio::io::duplex(1);
        let mut bytes = [0; 2];
        remote.write_all(&[1]).await.unwrap();
        let started = tokio::time::Instant::now();
        let read = read_file_bytes(&mut local, &mut bytes).await.unwrap_err();
        assert!(read.to_string().contains("idle timeout"));
        assert_eq!(bytes, [1, 0]);
        assert_eq!(started.elapsed(), FILE_STREAM_IDLE);

        let write = write_file_bytes(&mut local, &[2, 3]).await.unwrap_err();
        assert!(write.to_string().contains("idle timeout"));
        assert_eq!(started.elapsed(), FILE_STREAM_IDLE * 2);
        assert_eq!(remote.read_u8().await.unwrap(), 2);

        remote.shutdown().await.unwrap();
        let eof = read_file_bytes(&mut local, &mut bytes).await.unwrap_err();
        assert!(eof.to_string().contains("incomplete transfer stream"));
        assert_eq!(started.elapsed(), FILE_STREAM_IDLE * 2);
    }

    #[test]
    fn reservations_apply_to_the_same_or_unknown_volume() {
        assert!(shares_transfer_volume(Some(1), Some(1)));
        assert!(!shares_transfer_volume(Some(1), Some(2)));
        assert!(shares_transfer_volume(Some(1), None));
        assert!(shares_transfer_volume(None, Some(2)));
    }

    #[test]
    fn transfer_rate_counts_bytes_across_small_files() {
        let mut rate = TransferRate::default();
        rate.sample(1024, 2048);
        let (speed, eta) = rate.sample(1024, 1024);
        assert!(speed > 0);
        assert!(eta.is_some());
    }
    use tempfile::tempdir;

    #[test]
    fn sanitize_unix_mode_strips_exec_special_and_write_bits() {
        assert_eq!(sanitize_received_unix_mode(0o4777), 0o644);
        assert_eq!(sanitize_received_unix_mode(0o2755), 0o644);
        assert_eq!(sanitize_received_unix_mode(0o1777), 0o644);
        assert_eq!(sanitize_received_unix_mode(0o755), 0o644);
        assert_eq!(sanitize_received_unix_mode(0o600), 0o600);
        assert_eq!(sanitize_received_unix_mode(0o000), 0o600);
        assert_eq!(sanitize_received_unix_mode(0o640), 0o640);
    }

    #[test]
    fn collect_entries_disambiguates_colliding_root_basenames() {
        let dir = tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        std::fs::create_dir_all(a.join("shared")).unwrap();
        std::fs::create_dir_all(b.join("shared")).unwrap();
        let file_a = a.join("doc.txt");
        let file_b = b.join("doc.txt");
        std::fs::write(&file_a, b"first").unwrap();
        std::fs::write(&file_b, b"second").unwrap();
        std::fs::write(a.join("shared/inner.txt"), b"inner-a").unwrap();
        std::fs::write(b.join("shared/inner.txt"), b"inner-b").unwrap();

        let (entries, sources, total_bytes) =
            collect_transfer_entries(&[file_a, file_b, a.join("shared"), b.join("shared")])
                .unwrap();

        let file_rels: Vec<&str> = entries
            .iter()
            .filter(|e| !e.is_dir)
            .map(|e| e.relative_path.as_str())
            .collect();
        assert_eq!(file_rels.len(), 4);
        assert_eq!(sources.len(), 4);
        assert_eq!(
            total_bytes,
            (b"first".len() + b"second".len() + b"inner-a".len() + b"inner-b".len()) as u64
        );
        let unique: HashSet<&str> = file_rels.iter().copied().collect();
        assert_eq!(unique.len(), 4, "duplicate relative paths: {file_rels:?}");
        assert!(unique.contains("doc.txt"));
        assert!(unique.contains("doc (2).txt"));
        assert!(unique.contains("shared/inner.txt"));
        assert!(unique.contains("shared (2)/inner.txt"));
        let mut names = HashSet::new();
        assert_eq!(
            disambiguate_root_name("backup.tar.gz", false, &mut names),
            "backup.tar.gz"
        );
        assert_eq!(
            disambiguate_root_name("backup.tar.gz", false, &mut names),
            "backup (2).tar.gz"
        );
    }

    #[test]
    fn incoming_names_preserve_directory_relationships_and_disambiguate_collisions() {
        let entries = [
            ("Photos", true),
            ("Photos/Notes?.txt", false),
            ("Photos/Notes_.txt", false),
            ("Photos/aux.c", false),
            ("Photos/12:00.log", false),
            ("Photos/Icon\r", false),
        ];
        let mut entries: Vec<_> = entries
            .into_iter()
            .enumerate()
            .map(|(index, (path, is_dir))| TransferFileEntry {
                file_index: index as u32,
                relative_path: path.into(),
                size_bytes: u64::from(!is_dir),
                is_dir,
                mime_type: None,
                unix_mode: None,
            })
            .collect();
        let renamed = prepare_incoming_names(&mut entries, true).unwrap();
        assert_eq!(renamed.len(), 5);
        assert_eq!(entries[1].relative_path, "Photos/Notes_.txt");
        assert_eq!(entries[2].relative_path, "Photos/Notes_ (2).txt");
        assert_eq!(entries[3].relative_path, "Photos/_aux.c");
        assert_eq!(entries[4].relative_path, "Photos/12_00.log");
        assert_eq!(entries[5].relative_path, "Photos/Icon_");
        entries[5].relative_path = "Photos/../escape".into();
        assert!(prepare_incoming_names(&mut entries, true).is_err());
    }

    #[test]
    fn skipped_sources_are_reported_without_losing_readable_files() {
        let dir = tempdir().unwrap();
        let readable = dir.path().join("included.txt");
        std::fs::write(&readable, b"included").unwrap();
        let manifest =
            collect_transfer_manifest(&[readable, dir.path().join("missing.txt")]).unwrap();
        assert_eq!(manifest.entries.len(), 1);
        assert_eq!(manifest.skipped_count, 1);
        assert!(manifest.skipped[0].contains("missing.txt"));
    }

    #[test]
    fn mark_cancelled_discards_temp_part_files_and_prepare_retry_rearms_failed_outgoing() {
        let dir = tempdir().unwrap();
        let save_dir = dir.path().canonicalize().unwrap();
        let store = FileTransferStore::new(save_dir.clone(), true);
        std::fs::create_dir(save_dir.join("Photos")).unwrap();
        std::fs::write(save_dir.join("Photos/existing.txt"), b"existing").unwrap();
        assert!(check_transfer_space(&save_dir, u64::MAX).is_err());

        // Incoming transfer cancellation discards .unisync-part temp files.
        let now = now_unix_ms();
        let in_id = Uuid::new_v4();
        let peer_id = DeviceId::from_ed25519_pub(&[7u8; 32]);
        let in_snap = TransferSnapshot {
            transfer_id: in_id,
            direction: TransferDirection::Incoming,
            peer_device_id: peer_id,
            peer_device_name: "Peer".into(),
            entries: vec![TransferFileEntry {
                file_index: 0,
                relative_path: "Photos/sub/secret.bin".into(),
                size_bytes: 1024,
                is_dir: false,
                mime_type: None,
                unix_mode: None,
            }],
            total_files: 1,
            completed_files: 0,
            total_bytes: 1024,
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
        assert!(store.insert_incoming(in_snap).unwrap());
        let accepted = store
            .decide_incoming(in_id, Some(save_dir.clone()), None)
            .unwrap();
        assert_eq!(
            accepted.entries[0].relative_path,
            "Photos (2)/sub/secret.bin"
        );
        assert!(save_dir.join("Photos (2)/sub").is_dir());
        assert_eq!(
            std::fs::read(save_dir.join("Photos/existing.txt"))
                .unwrap()
                .as_slice(),
            b"existing"
        );
        let part_path = store.partial_path(in_id, 0).unwrap();
        std::fs::write(&part_path, b"partial-data").unwrap();
        assert!(part_path.exists());
        store
            .update_state(in_id, |state| {
                state.snapshot.status = TransferStatus::Failed
            })
            .unwrap();
        store.clear_finished();
        assert!(
            part_path.exists(),
            "clearing history must preserve resumable data"
        );
        store.mark_cancelled(in_id, Some("revoked".into()), true);
        assert!(!part_path.exists(), "part file must be deleted on cancel");

        // Failed outgoing transfer can be re-armed via prepare_retry.
        let src_file = save_dir.join("outbound.txt");
        std::fs::write(&src_file, b"hello").unwrap();
        let out_id = Uuid::new_v4();
        let out_snap = TransferSnapshot {
            transfer_id: out_id,
            direction: TransferDirection::Outgoing,
            peer_device_id: peer_id,
            peer_device_name: "Peer".into(),
            entries: vec![TransferFileEntry {
                file_index: 0,
                relative_path: "outbound.txt".into(),
                size_bytes: 5,
                is_dir: false,
                mime_type: None,
                unix_mode: None,
            }],
            total_files: 1,
            completed_files: 0,
            total_bytes: 5,
            transferred_bytes: 0,
            bytes_per_sec: 0,
            eta_secs: None,
            current_file: None,
            status: TransferStatus::Failed,
            note: None,
            save_dir: None,
            saved_paths: Vec::new(),
            error: Some("network drop".into()),
            created_at_ms: now,
            updated_at_ms: now,
        };
        let (tx, _rx) = oneshot::channel();
        let mut sources = HashMap::new();
        sources.insert(0, src_file);
        store.insert_outgoing(out_snap, sources, tx).unwrap();
        assert!(!store.needs_outgoing_sources(out_id));
        let clip_id = Uuid::now_v7();
        store.update_state(out_id, |entry| {
            entry.sender_accepted = true;
            entry.source_items.push(clip_id);
        });
        assert!(store.needs_outgoing_sources(out_id));
        assert_eq!(store.pending_clip_transfer(peer_id, clip_id).unwrap().transfer_id, out_id);
        assert!(store.pending_clip_transfer(peer_id, Uuid::now_v7()).is_none());
        assert!(store.pending_clip_transfer(DeviceId([0xff; 16]), clip_id).is_none());
        let root = save_dir.parent().unwrap();
        assert_eq!(store.retained_stages(root).unwrap(), HashSet::from([save_dir.to_path_buf()]));
        let ((retried, cancel_flag, _notify, _rx2), offer_confirmed, _offer_note) =
            store.prepare_retry(out_id).unwrap();
        assert_eq!(retried.status, TransferStatus::Offered);
        assert!(retried.error.is_none());
        assert!(!cancel_flag.load(Ordering::Acquire));
        assert!(offer_confirmed);
        assert!(store.recovered_workers(peer_id).0.is_empty());

        // A reconnect triggered by Retry can claim the same failed stream
        // before the caller reaches prepare_retry. Only one worker may win.
        store.update_state(out_id, |entry| {
            entry.snapshot.status = TransferStatus::Failed;
            entry.restart_worker = true;
        });
        let (mut resumed, expired) = store.recovered_workers(peer_id);
        assert!(expired.is_empty());
        assert_eq!(resumed.len(), 1);
        let (snapshot, _, _, mut decisions) = resumed.pop().unwrap();
        assert_eq!(snapshot.status, TransferStatus::Transferring);
        assert!(store.prepare_retry(out_id).is_err());
        assert!(matches!(decisions.try_recv(), Err(oneshot::error::TryRecvError::Empty)));
        assert!(store.recovered_workers(peer_id).0.is_empty());
        assert!(!store.clear_finished().contains(&out_id));
        store.update_state(out_id, |entry| entry.snapshot.status = TransferStatus::Failed);
        assert_eq!(store.clear_finished(), vec![out_id]);
        assert!(store.clear_finished().is_empty());
        assert!(store.pending_clip_transfer(peer_id, clip_id).is_none());
        assert!(store.retained_stages(root).unwrap().is_empty());
    }
}
