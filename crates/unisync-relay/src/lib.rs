//! Tier 4 Zero-Knowledge Offline Mailbox Relay for UniSync.
//!
//! Stores client-encrypted `RelayEnvelope` blobs keyed by a 32-byte `circle_routing_tag`
//! (`BLAKE3(circle_id || epoch)`, so anyone who knows both can compute it). The server cannot
//! decrypt clipboard payloads, filenames, device names, or source applications. It does see
//! client addresses, the Circle's epoch number, and the time and size of every envelope. It
//! enforces pre-body Bearer authentication, per-IP rate limiting, concurrency and
//! global memory caps, per-tag monotonic sequences, automatic TTL expiration, and
//! crash-safe atomic on-disk persistence across restarts.

use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, Semaphore};
use tracing::{debug, info, warn};
use unisync_protocol::RelayEnvelope;
use uuid::Uuid;

/// Maximum serialized JSON envelope body accepted by POST /v1/envelopes (2 MiB).
pub const MAX_ENVELOPE_BODY_BYTES: usize = 2 * 1024 * 1024;
/// Maximum HTTP header block size (16 KiB).
const MAX_HEADER_BYTES: usize = 16 * 1024;
/// Timeout for reading an HTTP request on a single connection.
const HTTP_READ_TIMEOUT: Duration = Duration::from_secs(15);
/// Schema version for on-disk envelope metadata wrappers.
const DISK_SCHEMA_VERSION: u32 = 1;
/// Schema version for per-tag durable sequence state (`state.json`).
const STATE_SCHEMA_VERSION_V2: u32 = 2;
/// Maximum tracked IP entries in the in-memory rate limiter.
const MAX_RATE_LIMIT_IPS: usize = 10_000;
const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);
/// Time a client has to take a complete response.
const HTTP_WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// Serialized envelopes returned by one query. Clients stop reading at 9 MiB, and ask again from
/// the last entry they received.
const MAX_QUERY_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
/// The most a client without sequence numbers accepts. It cannot ask for the rest, so it gets
/// everything or an error.
const MAX_LEGACY_RESPONSE_BYTES: usize = 9 * 1024 * 1024;
/// Queries being answered at once, which bounds the memory their responses need.
const MAX_CONCURRENT_QUERIES: usize = 16;

#[derive(Debug, Clone)]
pub struct RelayConfig {
    pub bind_addr: SocketAddr,
    pub bearer_token: Option<String>,
    /// Optional on-disk directory for durable per-envelope persistence across restarts.
    /// When `None`, envelopes are stored in memory only.
    pub storage_dir: Option<PathBuf>,
    pub max_envelopes_per_tag: usize,
    pub max_total_tags: usize,
    pub max_ttl_secs: u64,
    /// Global ciphertext memory ceiling across all routing tags.
    pub max_total_bytes: usize,
    /// Maximum concurrent HTTP client connections.
    pub max_concurrent_connections: usize,
    /// Maximum concurrent connections from one IPv4 address or IPv6 /64 (`0` disables).
    pub max_connections_per_ip: usize,
    /// Maximum requests per IPv4 address or IPv6 /64 per minute (`0` disables rate limiting).
    pub rate_limit_per_ip_per_min: u32,
    /// Serve other machines without a token. Anyone who can reach the relay can then use it.
    pub allow_open: bool,
    /// Allowed browser CORS origins (exact origin strings, or `"*"`).
    pub allowed_origins: Vec<String>,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            bind_addr: ([0, 0, 0, 0], 8787).into(),
            bearer_token: None,
            storage_dir: None,
            max_envelopes_per_tag: 256,
            max_total_tags: 10_000,
            max_ttl_secs: 7 * 24 * 60 * 60, // 7 days
            max_total_bytes: 128 * 1024 * 1024,
            max_concurrent_connections: 256,
            max_connections_per_ip: 64,
            rate_limit_per_ip_per_min: 600,
            allow_open: false,
            allowed_origins: Vec::new(),
        }
    }
}

/// Maximum valid sequence value (positive signed-64-bit integer for SQLite compatibility).
const MAX_SEQUENCE: u64 = i64::MAX as u64;

/// A sequenced mailbox item returned by `GET /v1/mailboxes/<64-hex-tag>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailboxEntry {
    pub sequence: u64,
    pub envelope: RelayEnvelope,
}

#[derive(Debug, Clone)]
struct StoredEnvelope {
    sequence: u64,
    envelope: RelayEnvelope,
    expires_at_ms: u64,
    disk_path: Option<PathBuf>,
}

/// Legacy global sequence state (`state.json` v1).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct MailboxStateV1 {
    schema_version: u32,
    last_sequence: u64,
}

/// Durable per-tag high-water sequence state persisted at `<storage_dir>/state.json`
/// so sequence allocation stays strictly monotonic per routing tag across restarts AND
/// when all envelopes expire, without leaking cross-circle sequence gaps.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct MailboxStateV2 {
    schema_version: u32,
    legacy_global_floor: u64,
    tag_sequences: HashMap<String, u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedEnvelopeV1 {
    schema_version: u32,
    #[serde(default)]
    sequence: Option<u64>,
    stored_at_ms: u64,
    expires_at_ms: u64,
    envelope: RelayEnvelope,
}

#[derive(Debug)]
enum InsertError {
    BadRequest(&'static str),
    Capacity(&'static str),
    Storage(String),
}

struct MailboxStore {
    storage_dir: Option<PathBuf>,
    legacy_global_floor: u64,
    tag_sequences: HashMap<[u8; 32], u64>,
    state_dirty: bool,
    buckets: HashMap<[u8; 32], Vec<StoredEnvelope>>,
    total_ciphertext_bytes: usize,
}

struct IpRateLimiter {
    limit_per_min: u32,
    windows: Mutex<HashMap<IpAddr, (Instant, u32)>>,
}

impl IpRateLimiter {
    fn new(limit_per_min: u32) -> Self {
        Self {
            limit_per_min,
            windows: Mutex::new(HashMap::new()),
        }
    }

    fn allow(&self, ip: IpAddr) -> bool {
        if self.limit_per_min == 0 {
            return true;
        }
        let now = Instant::now();
        let mut map = self.windows.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= MAX_RATE_LIMIT_IPS {
            map.retain(|_, (started, _)| now.duration_since(*started) < RATE_LIMIT_WINDOW);
            if map.len() >= MAX_RATE_LIMIT_IPS {
                // Keep the counts of recent clients; forget the oldest tenth.
                let mut started: Vec<Instant> = map.values().map(|(at, _)| *at).collect();
                let (_, cutoff, _) = started.select_nth_unstable(MAX_RATE_LIMIT_IPS / 10);
                let cutoff = *cutoff;
                map.retain(|_, (at, _)| *at > cutoff);
            }
        }
        let entry = map.entry(source_network(ip)).or_insert((now, 0));
        if now.duration_since(entry.0) >= RATE_LIMIT_WINDOW {
            *entry = (now, 1);
            true
        } else if entry.1 < self.limit_per_min {
            entry.1 += 1;
            true
        } else {
            false
        }
    }
}

/// One household or server usually controls a whole IPv6 /64, so it counts as one client.
fn source_network(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) => IpAddr::V6((u128::from(v6) & !u128::from(u64::MAX)).into()),
        v4 => v4,
    }
}

/// Open connections per client network.
struct ConnectionCounter {
    max: usize,
    open: Mutex<HashMap<IpAddr, usize>>,
}

struct CountedConnection {
    counter: Arc<ConnectionCounter>,
    source: IpAddr,
}

impl ConnectionCounter {
    fn admit(self: &Arc<Self>, ip: IpAddr) -> Option<CountedConnection> {
        let source = source_network(ip);
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        let count = open.entry(source).or_insert(0);
        if self.max != 0 && *count >= self.max {
            return None;
        }
        *count += 1;
        Some(CountedConnection {
            counter: self.clone(),
            source,
        })
    }
}

impl Drop for CountedConnection {
    fn drop(&mut self) {
        let mut open = self.counter.open.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = open.get_mut(&self.source) {
            *count -= 1;
            if *count == 0 {
                open.remove(&self.source);
            }
        }
    }
}

/// Upper bound on an envelope's size as JSON, where every ciphertext byte is a decimal number.
fn serialized_size(e: &RelayEnvelope) -> usize {
    let digits = |b: &u8| match b {
        0..=9 => 2,
        10..=99 => 3,
        _ => 4,
    };
    e.ciphertext.iter().map(digits).sum::<usize>() + 1024
}

fn envelope_declared_expires_at_ms(e: &RelayEnvelope) -> u64 {
    e.created_at_ms
        .saturating_add(e.ttl_secs.saturating_mul(1000))
}

fn compute_effective_expires_at_ms(e: &RelayEnvelope, now_ms: u64, max_ttl_secs: u64) -> u64 {
    let max_deadline = now_ms.saturating_add(max_ttl_secs.saturating_mul(1000));
    envelope_declared_expires_at_ms(e).min(max_deadline)
}

fn envelopes_root(storage_dir: &Path) -> PathBuf {
    storage_dir.join("envelopes")
}

fn state_file_path(storage_dir: &Path) -> PathBuf {
    storage_dir.join("state.json")
}

fn tag_dir_path(storage_dir: &Path, tag: &[u8; 32]) -> PathBuf {
    envelopes_root(storage_dir).join(hex::encode(tag))
}

fn envelope_file_path(storage_dir: &Path, tag: &[u8; 32], envelope_id: Uuid) -> PathBuf {
    tag_dir_path(storage_dir, tag).join(format!("{envelope_id}.json"))
}

#[cfg(windows)]
fn replace_file_atomic(src: &Path, dst: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;

    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(src: *const u16, dst: *const u16, flags: u32) -> i32;
    }

    let src_wide: Vec<u16> = src
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst_wide: Vec<u16> = dst
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    // SAFETY: Both pointers are valid NUL-terminated UTF-16 paths for the call duration.
    // Callers flush `src` with `sync_all()` prior to atomic rename.
    let ok = unsafe {
        MoveFileExW(
            src_wide.as_ptr(),
            dst_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(windows))]
fn replace_file_atomic(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::rename(src, dst)
}

fn write_atomic_file(
    dir: &Path,
    tmp_prefix: &str,
    final_path: &Path,
    payload: &[u8],
) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let mut nonce = [0u8; 8];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let tmp_name = format!(
        ".{tmp_prefix}.{}.{}.tmp",
        std::process::id(),
        hex::encode(nonce)
    );
    let tmp_path = dir.join(tmp_name);

    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let write_res = (|| -> std::io::Result<()> {
        let mut f = opts.open(&tmp_path)?;
        f.write_all(payload)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = replace_file_atomic(&tmp_path, final_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    sync_directory(dir)
}

#[cfg(test)]
thread_local! {
    static FAIL_NEXT_SYNC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn sync_directory(_dir: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if FAIL_NEXT_SYNC.replace(false) {
        return Err(std::io::Error::other("injected directory sync failure"));
    }
    #[cfg(unix)]
    fs::File::open(_dir)?.sync_all()?;
    Ok(())
}

/// Make each new storage directory entry durable before descending into it.
/// A bare relative storage name has the current directory as its parent.
#[cfg(unix)]
fn create_storage_root(
    root: &Path,
    mut sync_parent: impl FnMut(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let root = std::path::absolute(root)?;
    let mut missing = Vec::new();
    for dir in root.ancestors() {
        if dir.try_exists()? {
            break;
        }
        missing.push(dir);
    }
    for dir in missing.into_iter().rev() {
        let parent = dir
            .parent()
            .ok_or_else(|| std::io::Error::other("missing filesystem root"))?;
        let created = match fs::create_dir(dir) {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && dir.is_dir() => false,
            Err(e) => return Err(e),
        };
        if let Err(err) = sync_parent(parent) {
            // Leave a retry able to recreate and sync the entry. Never remove
            // a pre-existing directory or anything another writer put inside.
            if created {
                fs::remove_dir(dir).map_err(|cleanup| {
                    std::io::Error::new(
                        err.kind(),
                        format!("parent sync failed: {err}. Directory cleanup failed: {cleanup}"),
                    )
                })?;
            }
            return Err(err);
        }
    }
    Ok(())
}

fn persist_state_atomic(
    storage_dir: &Path,
    legacy_global_floor: u64,
    tag_sequences: &HashMap<[u8; 32], u64>,
) -> std::io::Result<()> {
    let state = MailboxStateV2 {
        schema_version: STATE_SCHEMA_VERSION_V2,
        legacy_global_floor,
        tag_sequences: tag_sequences
            .iter()
            .map(|(tag, seq)| (hex::encode(tag), *seq))
            .collect(),
    };
    let payload = serde_json::to_vec(&state)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    write_atomic_file(storage_dir, "state", &state_file_path(storage_dir), &payload)
}

type SequenceFloors = (u64, HashMap<[u8; 32], u64>);

fn load_persisted_state(storage_dir: &Path) -> std::io::Result<SequenceFloors> {
    use std::io::{Error, ErrorKind};
    let bytes = match fs::read(state_file_path(storage_dir)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok((0, HashMap::new())),
        Err(e) => return Err(e),
    };
    let invalid = || Error::new(ErrorKind::InvalidData, "invalid relay sequence state");
    if let Ok(state) = serde_json::from_slice::<MailboxStateV2>(&bytes) {
        if state.schema_version != STATE_SCHEMA_VERSION_V2
            || state.legacy_global_floor > MAX_SEQUENCE
        {
            return Err(invalid());
        }
        let mut sequences = HashMap::new();
        for (key, seq) in state.tag_sequences {
            let tag = parse_routing_tag_hex(&key).ok_or_else(invalid)?;
            if seq > MAX_SEQUENCE || sequences.insert(tag, seq).is_some() {
                return Err(invalid());
            }
        }
        return Ok((state.legacy_global_floor, sequences));
    }
    let legacy = serde_json::from_slice::<MailboxStateV1>(&bytes).map_err(|_| invalid())?;
    if legacy.schema_version != DISK_SCHEMA_VERSION || legacy.last_sequence > MAX_SEQUENCE {
        return Err(invalid());
    }
    Ok((legacy.last_sequence, HashMap::new()))
}

fn remove_stored_file(storage_dir: &Path, stored: &StoredEnvelope) {
    let path = stored.disk_path.clone().unwrap_or_else(|| {
        envelope_file_path(
            storage_dir,
            &stored.envelope.circle_routing_tag,
            stored.envelope.envelope_id,
        )
    });
    if let Err(err) = fs::remove_file(&path) {
        if err.kind() != std::io::ErrorKind::NotFound {
            warn!(
                "failed deleting expired/evicted relay file {}: {err}",
                path.display()
            );
        }
    }
}

fn cleanup_empty_tag_dir(storage_dir: &Path, tag: &[u8; 32]) {
    let dir = tag_dir_path(storage_dir, tag);
    let _ = fs::remove_dir(&dir);
}

fn persist_envelope_atomic(
    storage_dir: &Path,
    stored: &StoredEnvelope,
    now_ms: u64,
) -> std::io::Result<PathBuf> {
    let tag = &stored.envelope.circle_routing_tag;
    let dir = tag_dir_path(storage_dir, tag);
    let final_path = envelope_file_path(storage_dir, tag, stored.envelope.envelope_id);
    let prefix = stored.envelope.envelope_id.to_string();

    let persisted = PersistedEnvelopeV1 {
        schema_version: DISK_SCHEMA_VERSION,
        sequence: Some(stored.sequence),
        stored_at_ms: now_ms,
        expires_at_ms: stored.expires_at_ms,
        envelope: stored.envelope.clone(),
    };
    let payload = serde_json::to_vec(&persisted)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

    write_atomic_file(&dir, &prefix, &final_path, &payload)?;
    // A tag directory may itself be new. Sync its entry in the parent
    // before reporting success for the first durable copy of a sequence.
    #[cfg(unix)]
    sync_directory(&envelopes_root(storage_dir))?;
    Ok(final_path)
}

struct DecodedDiskEnvelope {
    sequence: Option<u64>,
    envelope: RelayEnvelope,
    expires_at_ms: u64,
    disk_path: PathBuf,
}

fn decode_persisted_file(
    bytes: &[u8],
    expected_tag: &[u8; 32],
    file_path: &Path,
    now_ms: u64,
    max_ttl_secs: u64,
) -> Option<DecodedDiskEnvelope> {
    if let Ok(v1) = serde_json::from_slice::<PersistedEnvelopeV1>(bytes) {
        if v1.schema_version == DISK_SCHEMA_VERSION
            && v1.envelope.circle_routing_tag == *expected_tag
            && v1.envelope.ttl_secs > 0
            && !v1.envelope.ciphertext.is_empty()
        {
            let max_deadline = now_ms.saturating_add(max_ttl_secs.saturating_mul(1000));
            let expires_at_ms = v1.expires_at_ms.min(max_deadline);
            let sequence = v1.sequence.filter(|&s| (1..=MAX_SEQUENCE).contains(&s));
            return Some(DecodedDiskEnvelope {
                sequence,
                envelope: v1.envelope,
                expires_at_ms,
                disk_path: file_path.to_path_buf(),
            });
        }
    }
    // Backward compatibility: also load raw serialized `RelayEnvelope` files.
    if let Ok(mut env) = serde_json::from_slice::<RelayEnvelope>(bytes) {
        if env.circle_routing_tag == *expected_tag
            && env.ttl_secs > 0
            && !env.ciphertext.is_empty()
        {
            if env.ttl_secs > max_ttl_secs {
                env.ttl_secs = max_ttl_secs;
            }
            let expires_at_ms = compute_effective_expires_at_ms(&env, now_ms, max_ttl_secs);
            return Some(DecodedDiskEnvelope {
                sequence: None,
                envelope: env,
                expires_at_ms,
                disk_path: file_path.to_path_buf(),
            });
        }
    }
    None
}

impl MailboxStore {
    fn open(
        storage_dir: Option<PathBuf>,
        now_ms: u64,
        max_per_tag: usize,
        max_ttl_secs: u64,
    ) -> std::io::Result<Self> {
        let mut store = Self {
            storage_dir: storage_dir.clone(),
            legacy_global_floor: 0,
            tag_sequences: HashMap::new(),
            state_dirty: false,
            buckets: HashMap::new(),
            total_ciphertext_bytes: 0,
        };

        let Some(root) = storage_dir else {
            return Ok(store);
        };

        #[cfg(unix)]
        create_storage_root(&root, sync_directory)?;
        // The root sync below also commits the envelopes directory entry.
        let env_root = envelopes_root(&root);
        fs::create_dir_all(&env_root)?;

        // Clean up any orphaned root-level temporary state files from interrupted writes
        if let Ok(root_entries) = fs::read_dir(&root) {
            for entry in root_entries.flatten() {
                let p = entry.path();
                if p.is_file()
                    && p.file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(|n| n.ends_with(".tmp"))
                {
                    let _ = fs::remove_file(&p);
                }
            }
        }

        let (legacy_floor, mut tag_sequences) = load_persisted_state(&root)?;
        // A preceding process may have seen a successful rename followed by
        // a failed directory sync. Confirm it before discarding any evidence.
        sync_directory(&root)?;
        store.legacy_global_floor = legacy_floor;
        let mut state_dirty = false;
        let mut sequenced_by_tag: HashMap<[u8; 32], Vec<StoredEnvelope>> = HashMap::new();
        let mut used_sequences_by_tag: HashMap<[u8; 32], HashSet<u64>> = HashMap::new();
        let mut seen_ids_by_tag: HashMap<[u8; 32], HashSet<Uuid>> = HashMap::new();
        let mut unsequenced_by_tag: HashMap<[u8; 32], Vec<DecodedDiskEnvelope>> = HashMap::new();
        let mut scanned_tags: Vec<[u8; 32]> = Vec::new();
        let mut expired_to_remove: Vec<PathBuf> = Vec::new();

        for entry in fs::read_dir(&env_root)? {
            let entry = entry?;
            let path = entry.path();
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some(tag) = parse_routing_tag_hex(name) else {
                continue;
            };
            scanned_tags.push(tag);

            for file_entry in fs::read_dir(&path)? {
                let file_entry = file_entry?;
                let file_path = file_entry.path();
                if !file_entry.file_type()?.is_file() {
                    continue;
                }
                let file_name = file_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("");
                if file_name.ends_with(".tmp") {
                    let _ = fs::remove_file(&file_path);
                    continue;
                }
                if !file_name.ends_with(".json") {
                    continue;
                }
                // An envelope can be the only durable copy of a sequence.
                let raw = fs::read(&file_path)?;
                let Some(decoded) =
                    decode_persisted_file(&raw, &tag, &file_path, now_ms, max_ttl_secs)
                else {
                    if Uuid::parse_str(file_name.trim_end_matches(".json")).is_ok() {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "corrupt persisted relay envelope",
                        ));
                    }
                    warn!(
                        "skipping unreadable/corrupt relay file {}",
                        file_path.display()
                    );
                    continue;
                };
                if decoded.expires_at_ms <= now_ms {
                    // Preserve high-water sequence before deleting expired files after state.json sync.
                    if let Some(seq) = decoded.sequence {
                        let hw = tag_sequences.entry(tag).or_insert(legacy_floor);
                        if seq > *hw {
                            *hw = seq;
                            state_dirty = true;
                        }
                    }
                    expired_to_remove.push(file_path);
                    continue;
                }
                let seen_ids = seen_ids_by_tag.entry(tag).or_default();
                if !seen_ids.insert(decoded.envelope.envelope_id) {
                    continue;
                }

                if let Some(seq) = decoded.sequence {
                    let used = used_sequences_by_tag.entry(tag).or_default();
                    if used.insert(seq) {
                        let hw = tag_sequences.entry(tag).or_insert(legacy_floor);
                        if seq > *hw {
                            *hw = seq;
                            state_dirty = true;
                        }
                        sequenced_by_tag.entry(tag).or_default().push(StoredEnvelope {
                            sequence: seq,
                            envelope: decoded.envelope,
                            expires_at_ms: decoded.expires_at_ms,
                            disk_path: Some(decoded.disk_path),
                        });
                        continue;
                    }
                }
                unsequenced_by_tag.entry(tag).or_default().push(decoded);
            }
        }

        // Assign durable per-tag monotonic sequences to legacy/unsequenced envelopes.
        for (tag, mut unsequenced) in unsequenced_by_tag {
            unsequenced.sort_by(|a, b| {
                a.envelope
                    .created_at_ms
                    .cmp(&b.envelope.created_at_ms)
                    .then_with(|| a.envelope.envelope_id.cmp(&b.envelope.envelope_id))
            });
            let hw = tag_sequences.entry(tag).or_insert(legacy_floor);
            for item in unsequenced {
                let Some(next_seq) = hw.checked_add(1).filter(|&s| s <= MAX_SEQUENCE) else {
                    warn!("relay sequence range exhausted during legacy migration");
                    break;
                };
                *hw = next_seq;
                state_dirty = true;
                let old_path = item.disk_path;
                let mut stored = StoredEnvelope {
                    sequence: next_seq,
                    envelope: item.envelope,
                    expires_at_ms: item.expires_at_ms,
                    disk_path: Some(old_path.clone()),
                };
                let new_path = persist_envelope_atomic(&root, &stored, now_ms)?;
                if new_path != old_path {
                    let _ = fs::remove_file(&old_path);
                }
                stored.disk_path = Some(new_path);
                sequenced_by_tag.entry(tag).or_default().push(stored);
            }
        }

        store.tag_sequences = tag_sequences;
        if state_dirty || (!state_file_path(&root).exists() && !store.tag_sequences.is_empty()) {
            persist_state_atomic(&root, store.legacy_global_floor, &store.tag_sequences)?;
        }
        for expired_path in expired_to_remove {
            let _ = fs::remove_file(&expired_path);
        }

        for tag in scanned_tags {
            let Some(mut loaded) = sequenced_by_tag.remove(&tag) else {
                cleanup_empty_tag_dir(&root, &tag);
                continue;
            };
            loaded.sort_by_key(|item| item.sequence);
            if loaded.len() > max_per_tag {
                let overflow = loaded.len() - max_per_tag;
                for dropped in loaded.drain(0..overflow) {
                    remove_stored_file(&root, &dropped);
                }
            }
            if loaded.is_empty() {
                cleanup_empty_tag_dir(&root, &tag);
            } else {
                for item in &loaded {
                    store.total_ciphertext_bytes = store
                        .total_ciphertext_bytes
                        .saturating_add(item.envelope.ciphertext.len());
                }
                store.buckets.insert(tag, loaded);
            }
        }

        Ok(store)
    }

    fn flush_state_before_deletions(&mut self) -> std::io::Result<()> {
        if !self.state_dirty {
            return Ok(());
        }
        if let Some(ref root) = self.storage_dir {
            persist_state_atomic(root, self.legacy_global_floor, &self.tag_sequences)?;
        }
        self.state_dirty = false;
        Ok(())
    }

    fn is_persistent(&self) -> bool {
        self.storage_dir.is_some()
    }

    #[allow(clippy::too_many_arguments)]
    fn insert(
        &mut self,
        mut env: RelayEnvelope,
        now_ms: u64,
        max_per_tag: usize,
        max_total_tags: usize,
        max_total_bytes: usize,
        max_ttl_secs: u64,
    ) -> Result<u64, InsertError> {
        if max_per_tag == 0 || max_total_tags == 0 || max_total_bytes == 0 {
            return Err(InsertError::Capacity("relay capacity reached"));
        }
        if env.ttl_secs == 0 {
            return Err(InsertError::BadRequest("envelope TTL must be > 0"));
        }
        if env.ciphertext.is_empty() {
            return Err(InsertError::BadRequest(
                "envelope ciphertext must not be empty",
            ));
        }
        if env.ttl_secs > max_ttl_secs {
            env.ttl_secs = max_ttl_secs;
        }
        let expires_at_ms = compute_effective_expires_at_ms(&env, now_ms, max_ttl_secs);
        if expires_at_ms <= now_ms {
            return Err(InsertError::BadRequest("envelope already expired"));
        }

        let tag = env.circle_routing_tag;

        // Evict expired entries in the target tag first — require durable state.json flush
        // BEFORE removing any envelope files so sequence floors can never regress on restart.
        let has_expired_in_tag = self
            .buckets
            .get(&tag)
            .is_some_and(|bucket| bucket.iter().any(|item| item.expires_at_ms <= now_ms));
        if has_expired_in_tag {
            self.flush_state_before_deletions().map_err(|e| {
                InsertError::Storage(format!(
                    "failed persisting state before expiration cleanup: {e}"
                ))
            })?;
            let mut expired_in_tag: Vec<StoredEnvelope> = Vec::new();
            let mut tag_emptied = false;
            if let Some(bucket) = self.buckets.get_mut(&tag) {
                let mut freed = 0usize;
                let mut kept = Vec::with_capacity(bucket.len());
                for item in bucket.drain(..) {
                    if item.expires_at_ms > now_ms {
                        kept.push(item);
                    } else {
                        freed = freed.saturating_add(item.envelope.ciphertext.len());
                        expired_in_tag.push(item);
                    }
                }
                *bucket = kept;
                self.total_ciphertext_bytes = self.total_ciphertext_bytes.saturating_sub(freed);
                if bucket.is_empty() {
                    self.buckets.remove(&tag);
                    tag_emptied = true;
                }
            }
            if let Some(ref r) = self.storage_dir {
                for item in &expired_in_tag {
                    remove_stored_file(r, item);
                }
                if tag_emptied {
                    cleanup_empty_tag_dir(r, &tag);
                }
            }
        }

        // Idempotent deduplication by envelope_id: preserve original sequence.
        if let Some(bucket) = self.buckets.get(&tag) {
            if let Some(existing) = bucket.iter().find(|e| e.envelope.envelope_id == env.envelope_id)
            {
                return Ok(existing.sequence);
            }
        }

        if !self.buckets.contains_key(&tag) && self.buckets.len() >= max_total_tags {
            self.evict_expired(now_ms).map_err(|e| {
                InsertError::Storage(format!(
                    "failed persisting state before expiration cleanup: {e}"
                ))
            })?;
            if self.buckets.len() >= max_total_tags {
                return Err(InsertError::Capacity("relay capacity reached"));
            }
        }

        let incoming_bytes = env.ciphertext.len();
        let evicted_by_fifo_bytes = self
            .buckets
            .get(&tag)
            .filter(|b| b.len() >= max_per_tag)
            .and_then(|b| b.first())
            .map(|e| e.envelope.ciphertext.len())
            .unwrap_or(0);
        if self
            .total_ciphertext_bytes
            .saturating_sub(evicted_by_fifo_bytes)
            .saturating_add(incoming_bytes)
            > max_total_bytes
        {
            self.evict_expired(now_ms).map_err(|e| {
                InsertError::Storage(format!(
                    "failed persisting state before expiration cleanup: {e}"
                ))
            })?;
            let evicted_by_fifo_bytes = self
                .buckets
                .get(&tag)
                .filter(|b| b.len() >= max_per_tag)
                .and_then(|b| b.first())
                .map(|e| e.envelope.ciphertext.len())
                .unwrap_or(0);
            if self
                .total_ciphertext_bytes
                .saturating_sub(evicted_by_fifo_bytes)
                .saturating_add(incoming_bytes)
                > max_total_bytes
            {
                return Err(InsertError::Capacity("relay memory capacity reached"));
            }
        }

        // Bound inactive `tag_sequences` entries so rotating short-TTL tags cannot grow RAM
        // or `state.json` unboundedly; preserve monotonicity via `legacy_global_floor`.
        let max_tracked_tags = max_total_tags.saturating_mul(4).max(1);
        let needs_prune =
            !self.tag_sequences.contains_key(&tag) && self.tag_sequences.len() >= max_tracked_tags;
        if needs_prune {
            self.evict_expired(now_ms).map_err(|e| {
                InsertError::Storage(format!(
                    "failed persisting state before expiration cleanup: {e}"
                ))
            })?;
        }
        let still_needs_prune =
            !self.tag_sequences.contains_key(&tag) && self.tag_sequences.len() >= max_tracked_tags;
        let mut pruned_state = None;
        let current_tag_seq = if still_needs_prune {
            let mut next_legacy_floor = self.legacy_global_floor;
            let mut next_sequences = self.tag_sequences.clone();
            next_sequences.retain(|tracked_tag, seq| {
                if self.buckets.contains_key(tracked_tag) {
                    true
                } else {
                    next_legacy_floor = next_legacy_floor.max(*seq);
                    false
                }
            });
            let cur = next_sequences
                .get(&tag)
                .copied()
                .unwrap_or(next_legacy_floor);
            pruned_state = Some((next_legacy_floor, next_sequences));
            cur
        } else {
            self.tag_sequences
                .get(&tag)
                .copied()
                .unwrap_or(self.legacy_global_floor)
        };
        let next_seq = current_tag_seq
            .checked_add(1)
            .filter(|&s| s <= MAX_SEQUENCE)
            .ok_or_else(|| InsertError::Storage("mailbox sequence exhausted".into()))?;

        let mut stored = StoredEnvelope {
            sequence: next_seq,
            envelope: env,
            expires_at_ms,
            disk_path: None,
        };

        // Durably commit envelope (embedding `sequence`) BEFORE mutating in-memory state
        // or returning 202 Accepted. Whenever this insert will prune inactive tags or evict
        // an existing FIFO envelope from disk, flush `state.json` atomically FIRST and abort
        // cleanly on failure so sequence numbers can never regress or repeat after restart.
        let will_evict_fifo = self
            .buckets
            .get(&tag)
            .is_some_and(|b| b.len() >= max_per_tag);
        if let Some((next_legacy_floor, mut next_sequences)) = pruned_state {
            next_sequences.insert(tag, next_seq);
            if let Some(ref root) = self.storage_dir {
                persist_state_atomic(root, next_legacy_floor, &next_sequences)
                    .map_err(|e| InsertError::Storage(format!("failed persisting state: {e}")))?;
                self.legacy_global_floor = next_legacy_floor;
                self.tag_sequences = next_sequences;
                self.state_dirty = false;
                let written_path = persist_envelope_atomic(root, &stored, now_ms).map_err(|e| {
                    InsertError::Storage(format!("failed persisting envelope: {e}"))
                })?;
                stored.disk_path = Some(written_path);
            } else {
                self.legacy_global_floor = next_legacy_floor;
                self.tag_sequences = next_sequences;
            }
        } else if let Some(ref root) = self.storage_dir {
            if will_evict_fifo {
                let mut next_sequences = self.tag_sequences.clone();
                next_sequences.insert(tag, next_seq);
                persist_state_atomic(root, self.legacy_global_floor, &next_sequences)
                    .map_err(|e| InsertError::Storage(format!("failed persisting state: {e}")))?;
                self.tag_sequences = next_sequences;
                self.state_dirty = false;
                let written_path = persist_envelope_atomic(root, &stored, now_ms).map_err(|e| {
                    InsertError::Storage(format!("failed persisting envelope: {e}"))
                })?;
                stored.disk_path = Some(written_path);
            } else {
                // A failed directory sync can leave a visible renamed file.
                // Reserve this sequence even on error so a later insert cannot
                // reuse it while the earlier envelope might survive restart.
                self.tag_sequences.insert(tag, next_seq);
                self.state_dirty = true;
                let written_path = persist_envelope_atomic(root, &stored, now_ms).map_err(|e| {
                    InsertError::Storage(format!("failed persisting envelope: {e}"))
                })?;
                stored.disk_path = Some(written_path);
            }
        } else {
            self.tag_sequences.insert(tag, next_seq);
        }

        self.total_ciphertext_bytes = self.total_ciphertext_bytes.saturating_add(incoming_bytes);
        let mut dropped_overflow: Vec<StoredEnvelope> = Vec::new();
        {
            let bucket = self.buckets.entry(tag).or_default();
            bucket.push(stored);
            if bucket.len() > max_per_tag {
                let overflow = bucket.len() - max_per_tag;
                for dropped in bucket.drain(0..overflow) {
                    self.total_ciphertext_bytes = self
                        .total_ciphertext_bytes
                        .saturating_sub(dropped.envelope.ciphertext.len());
                    dropped_overflow.push(dropped);
                }
            }
        }
        if !dropped_overflow.is_empty() {
            match self.flush_state_before_deletions() {
                Ok(()) => {
                    if let Some(ref r) = self.storage_dir {
                        for dropped in &dropped_overflow {
                            remove_stored_file(r, dropped);
                        }
                    }
                }
                Err(err) => {
                    warn!(
                        "aborting overflow relay file deletion after state flush failure: {err}"
                    );
                }
            }
        }

        Ok(next_seq)
    }

    fn query_legacy(
        &mut self,
        tag: &[u8; 32],
        since_ms: u64,
        now_ms: u64,
    ) -> Option<Vec<RelayEnvelope>> {
        let (res, has_expired) = {
            let Some(bucket) = self.buckets.get(tag) else {
                return Some(Vec::new());
            };
            let mut has_expired = false;
            let mut res = Vec::new();
            for item in bucket {
                if item.expires_at_ms > now_ms {
                    if item.envelope.created_at_ms >= since_ms {
                        res.push(&item.envelope);
                    }
                } else {
                    has_expired = true;
                }
            }
            res.sort_by(|a: &&RelayEnvelope, b| {
                a.created_at_ms
                    .cmp(&b.created_at_ms)
                    .then_with(|| a.envelope_id.cmp(&b.envelope_id))
            });
            // The size counts before anything is copied. `None` means it does not fit.
            let size: usize = res.iter().map(|envelope| serialized_size(envelope)).sum();
            let res = (size <= MAX_LEGACY_RESPONSE_BYTES)
                .then(|| res.into_iter().cloned().collect::<Vec<RelayEnvelope>>());
            (res, has_expired)
        };
        if has_expired {
            match self.flush_state_before_deletions() {
                Ok(()) => {
                    let mut expired: Vec<StoredEnvelope> = Vec::new();
                    let mut emptied = false;
                    if let Some(bucket) = self.buckets.get_mut(tag) {
                        let mut freed = 0usize;
                        let mut kept = Vec::with_capacity(bucket.len());
                        for item in bucket.drain(..) {
                            if item.expires_at_ms > now_ms {
                                kept.push(item);
                            } else {
                                freed = freed.saturating_add(item.envelope.ciphertext.len());
                                expired.push(item);
                            }
                        }
                        *bucket = kept;
                        self.total_ciphertext_bytes =
                            self.total_ciphertext_bytes.saturating_sub(freed);
                        if bucket.is_empty() {
                            emptied = true;
                        }
                    }
                    if emptied {
                        self.buckets.remove(tag);
                    }
                    if let Some(ref r) = self.storage_dir {
                        for item in &expired {
                            remove_stored_file(r, item);
                        }
                        if emptied {
                            cleanup_empty_tag_dir(r, tag);
                        }
                    }
                }
                Err(err) => {
                    warn!(
                        "aborting expired relay file deletion during legacy query after state flush failure: {err}"
                    );
                }
            }
        }
        res
    }

    fn query_mailbox(
        &mut self,
        tag: &[u8; 32],
        after_seq: u64,
        limit: usize,
        now_ms: u64,
    ) -> Vec<MailboxEntry> {
        let (res, has_expired) = {
            let Some(bucket) = self.buckets.get(tag) else {
                return Vec::new();
            };
            let mut has_expired = false;
            let mut res: Vec<MailboxEntry> = Vec::new();
            let mut size = 0usize;
            for item in bucket {
                if item.expires_at_ms > now_ms {
                    if item.sequence > after_seq && res.len() < limit {
                        size += serialized_size(&item.envelope);
                        if !res.is_empty() && size > MAX_QUERY_RESPONSE_BYTES {
                            // Later, smaller entries must not overtake this one.
                            size = usize::MAX / 2;
                            continue;
                        }
                        res.push(MailboxEntry {
                            sequence: item.sequence,
                            envelope: item.envelope.clone(),
                        });
                    }
                } else {
                    has_expired = true;
                }
            }
            (res, has_expired)
        };
        if has_expired {
            match self.flush_state_before_deletions() {
                Ok(()) => {
                    let mut expired: Vec<StoredEnvelope> = Vec::new();
                    let mut emptied = false;
                    if let Some(bucket) = self.buckets.get_mut(tag) {
                        let mut freed = 0usize;
                        let mut kept = Vec::with_capacity(bucket.len());
                        for item in bucket.drain(..) {
                            if item.expires_at_ms > now_ms {
                                kept.push(item);
                            } else {
                                freed = freed.saturating_add(item.envelope.ciphertext.len());
                                expired.push(item);
                            }
                        }
                        *bucket = kept;
                        self.total_ciphertext_bytes =
                            self.total_ciphertext_bytes.saturating_sub(freed);
                        if bucket.is_empty() {
                            emptied = true;
                        }
                    }
                    if emptied {
                        self.buckets.remove(tag);
                    }
                    if let Some(ref r) = self.storage_dir {
                        for item in &expired {
                            remove_stored_file(r, item);
                        }
                        if emptied {
                            cleanup_empty_tag_dir(r, tag);
                        }
                    }
                }
                Err(err) => {
                    warn!(
                        "aborting expired relay file deletion during mailbox query after state flush failure: {err}"
                    );
                }
            }
        }
        res
    }

    fn evict_expired(&mut self, now_ms: u64) -> std::io::Result<usize> {
        let has_expired = self
            .buckets
            .values()
            .any(|bucket| bucket.iter().any(|item| item.expires_at_ms <= now_ms));
        if !has_expired {
            return Ok(0);
        }
        self.flush_state_before_deletions()?;

        let mut expired: Vec<StoredEnvelope> = Vec::new();
        let mut emptied_tags: Vec<[u8; 32]> = Vec::new();
        let mut freed = 0usize;
        self.buckets.retain(|tag, bucket| {
            let mut kept = Vec::with_capacity(bucket.len());
            for item in bucket.drain(..) {
                if item.expires_at_ms > now_ms {
                    kept.push(item);
                } else {
                    freed = freed.saturating_add(item.envelope.ciphertext.len());
                    expired.push(item);
                }
            }
            *bucket = kept;
            if bucket.is_empty() {
                emptied_tags.push(*tag);
                false
            } else {
                true
            }
        });
        self.total_ciphertext_bytes = self.total_ciphertext_bytes.saturating_sub(freed);
        let removed = expired.len();
        if removed > 0 {
            if let Some(ref r) = self.storage_dir {
                for item in &expired {
                    remove_stored_file(r, item);
                }
                for tag in &emptied_tags {
                    cleanup_empty_tag_dir(r, tag);
                }
            }
        }
        Ok(removed)
    }
}

pub struct RunningRelay {
    pub local_addr: SocketAddr,
    shutdown_tx: broadcast::Sender<()>,
}

impl RunningRelay {
    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(());
    }
}

/// Starts the zero-knowledge relay HTTP server on `config.bind_addr`.
pub async fn spawn_relay_server(config: RelayConfig) -> std::io::Result<RunningRelay> {
    if let Some(ref tok) = config.bearer_token {
        if tok.trim().is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "bearer_token must not be empty",
            ));
        }
    }
    if config.bearer_token.is_none() && !config.allow_open && !config.bind_addr.ip().is_loopback() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "refusing to serve other machines without a token: set --token (UNISYNC_RELAY_TOKEN), \
             bind to 127.0.0.1, or pass --allow-open to let anyone who can reach this relay use it",
        ));
    }
    let store = MailboxStore::open(
        config.storage_dir.clone(),
        now_ms(),
        config.max_envelopes_per_tag,
        config.max_ttl_secs,
    )?;
    let listener = TcpListener::bind(config.bind_addr).await?;
    let local_addr = listener.local_addr()?;
    let persistent = store.is_persistent();
    let store = Arc::new(Mutex::new(store));
    let conn_limit = Arc::new(Semaphore::new(config.max_concurrent_connections.max(1)));
    let query_limit = Arc::new(Semaphore::new(MAX_CONCURRENT_QUERIES));
    let connections = Arc::new(ConnectionCounter {
        max: config.max_connections_per_ip,
        open: Mutex::new(HashMap::new()),
    });
    let rate_limiter = Arc::new(IpRateLimiter::new(config.rate_limit_per_ip_per_min));
    let expected_token_hash = config
        .bearer_token
        .as_ref()
        .map(|tok| *blake3::hash(tok.as_bytes()).as_bytes());
    let cfg = Arc::new(config);
    let (shutdown_tx, _) = broadcast::channel(8);

    // Periodic expired-envelope GC (evicts from both memory and disk)
    {
        let store_gc = store.clone();
        let mut stop = shutdown_tx.subscribe();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(60));
            loop {
                tokio::select! {
                    _ = stop.recv() => break,
                    _ = tick.tick() => {
                        let s = store_gc.clone();
                        let res = tokio::task::spawn_blocking(move || {
                            s.lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .evict_expired(now_ms())
                        })
                        .await;
                        match res {
                            Ok(Ok(removed)) if removed > 0 => {
                                debug!("relay GC evicted {removed} expired envelopes");
                            }
                            Ok(Err(err)) => {
                                warn!("relay GC aborted expired-envelope deletion after state flush failure: {err}");
                            }
                            _ => {}
                        }
                    }
                }
            }
        });
    }

    // Accept loop
    {
        let mut stop = shutdown_tx.subscribe();
        tokio::spawn(async move {
            info!(
                "UniSync relay listening on http://{local_addr} (persistent={persistent})"
            );
            if !local_addr.ip().is_loopback() {
                if expected_token_hash.is_none() {
                    warn!("no token is set: anyone who can reach this relay can use it");
                }
                warn!("this relay speaks plain HTTP: put it behind a TLS proxy or a VPN");
            }
            loop {
                let permit = tokio::select! {
                    _ = stop.recv() => break,
                    p = conn_limit.clone().acquire_owned() => match p {
                        Ok(p) => p,
                        Err(_) => break,
                    }
                };
                tokio::select! {
                    _ = stop.recv() => break,
                    accepted = listener.accept() => {
                        let (stream, peer) = match accepted {
                            Ok(v) => v,
                            Err(err) => {
                                warn!("relay accept error: {err}");
                                drop(permit);
                                tokio::time::sleep(Duration::from_millis(50)).await;
                                continue;
                            }
                        };
                        let Some(counted) = connections.admit(peer.ip()) else {
                            debug!("relay refused a connection over the per-address limit");
                            continue;
                        };
                        let queries_c = query_limit.clone();
                        let store_c = store.clone();
                        let cfg_c = cfg.clone();
                        let limiter_c = rate_limiter.clone();
                        tokio::spawn(async move {
                            let _permit = permit;
                            let _counted = counted;
                            if let Err(e) = handle_http_conn(
                                stream,
                                peer.ip(),
                                store_c,
                                cfg_c,
                                expected_token_hash,
                                limiter_c,
                                queries_c,
                            )
                            .await
                            {
                                debug!("relay client error: {e}");
                            }
                        });
                    }
                }
            }
        });
    }

    Ok(RunningRelay {
        local_addr,
        shutdown_tx,
    })
}

fn resolve_cors_origin<'a>(origin: Option<&'a str>, allowed: &[String]) -> Option<&'a str> {
    if allowed.is_empty() {
        return None;
    }
    if allowed.iter().any(|o| o == "*") {
        return Some("*");
    }
    let req_origin = origin?;
    if allowed.iter().any(|o| o == req_origin) {
        Some(req_origin)
    } else {
        None
    }
}

async fn handle_http_conn(
    mut stream: TcpStream,
    peer_ip: IpAddr,
    store: Arc<Mutex<MailboxStore>>,
    cfg: Arc<RelayConfig>,
    expected_token_hash: Option<[u8; 32]>,
    rate_limiter: Arc<IpRateLimiter>,
    query_limit: Arc<Semaphore>,
) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];

    // Read until end of HTTP headers (\r\n\r\n) with bounded timeout
    let header_end = match tokio::time::timeout(HTTP_READ_TIMEOUT, async {
        loop {
            if let Some(pos) = find_header_end(&buf) {
                return Ok(Some(pos));
            }
            if buf.len() > MAX_HEADER_BYTES {
                return Ok(None);
            }
            let n = stream.read(&mut chunk).await?;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "EOF before headers",
                ));
            }
            buf.extend_from_slice(&chunk[..n]);
        }
    })
    .await
    {
        Ok(Ok(Some(pos))) => pos,
        Ok(Ok(None)) => {
            write_json_resp(
                &mut stream,
                431,
                "Request Header Fields Too Large",
                r#"{"error":"headers too large"}"#,
                None,
            )
            .await?;
            return Ok(());
        }
        Ok(Err(_)) | Err(_) => return Ok(()),
    };

    let header_str = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = header_str.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/").to_string();

    let mut content_length: Option<usize> = None;
    let mut has_transfer_encoding = false;
    let mut auth_header: Option<String> = None;
    let mut origin_header: Option<String> = None;

    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if key == "content-length" {
                if content_length.is_some() {
                    write_json_resp(
                        &mut stream,
                        400,
                        "Bad Request",
                        r#"{"error":"duplicate Content-Length"}"#,
                        None,
                    )
                    .await?;
                    return Ok(());
                }
                match val.parse::<usize>() {
                    Ok(n) => content_length = Some(n),
                    Err(_) => {
                        write_json_resp(
                            &mut stream,
                            400,
                            "Bad Request",
                            r#"{"error":"invalid Content-Length"}"#,
                            None,
                        )
                        .await?;
                        return Ok(());
                    }
                }
            } else if key == "transfer-encoding" {
                has_transfer_encoding = true;
            } else if key == "authorization" {
                auth_header = Some(val.to_string());
            } else if key == "origin" {
                origin_header = Some(val.to_string());
            }
        }
    }

    let cors_origin = resolve_cors_origin(origin_header.as_deref(), &cfg.allowed_origins);

    if !rate_limiter.allow(peer_ip) {
        write_json_resp(
            &mut stream,
            429,
            "Too Many Requests",
            r#"{"error":"rate limit exceeded"}"#,
            cors_origin,
        )
        .await?;
        return Ok(());
    }

    if has_transfer_encoding {
        write_json_resp(
            &mut stream,
            400,
            "Bad Request",
            r#"{"error":"Transfer-Encoding is not supported"}"#,
            cors_origin,
        )
        .await?;
        return Ok(());
    }

    let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));

    // Handle CORS preflight before auth and before reading body
    if method == "OPTIONS" {
        if let Some(allow_origin) = cors_origin {
            write_cors_preflight(&mut stream, allow_origin).await?;
        } else {
            write_json_resp(
                &mut stream,
                403,
                "Forbidden",
                r#"{"error":"origin not allowed"}"#,
                None,
            )
            .await?;
        }
        return Ok(());
    }

    // Unauthenticated health probe (`/healthz` and `/health`) — never leaks mailbox counts or sequences
    if method == "GET" && (path == "/healthz" || path == "/health") {
        let persistent = store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_persistent();
        let json = serde_json::json!({
            "ok": true,
            "service": "unisync-relay",
            "zero_knowledge": true,
            "persistent": persistent,
            "sequenced_mailboxes": true,
        })
        .to_string();
        write_json_resp(&mut stream, 200, "OK", &json, cors_origin).await?;
        return Ok(());
    }

    // Verify Bearer token BEFORE reading request body bytes (constant-time hash comparison)
    if let Some(expected_hash) = expected_token_hash {
        let provided = auth_header
            .as_deref()
            .and_then(|h| h.strip_prefix("Bearer "))
            .unwrap_or("");
        let provided_hash = blake3::hash(provided.as_bytes());
        let ok: bool = provided_hash.as_bytes().ct_eq(&expected_hash).into();
        if !ok {
            write_json_resp(
                &mut stream,
                401,
                "Unauthorized",
                r#"{"error":"unauthorized"}"#,
                cors_origin,
            )
            .await?;
            return Ok(());
        }
    }

    let content_length = content_length.unwrap_or(0);
    if content_length > MAX_ENVELOPE_BODY_BYTES {
        write_json_resp(
            &mut stream,
            413,
            "Payload Too Large",
            r#"{"error":"payload too large"}"#,
            cors_origin,
        )
        .await?;
        return Ok(());
    }

    match (method.as_str(), path) {
        ("POST", "/v1/envelopes") => {
            let body_start = header_end + 4;
            let read_body = tokio::time::timeout(HTTP_READ_TIMEOUT, async {
                while buf.len() - body_start < content_length {
                    let remaining = content_length - (buf.len() - body_start);
                    let to_read = remaining.min(chunk.len());
                    let n = stream.read(&mut chunk[..to_read]).await?;
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                Ok::<(), std::io::Error>(())
            })
            .await;

            match read_body {
                Ok(Ok(())) => {}
                Ok(Err(_)) | Err(_) => return Ok(()),
            }

            if buf.len() - body_start < content_length {
                write_json_resp(
                    &mut stream,
                    400,
                    "Bad Request",
                    r#"{"error":"incomplete request body"}"#,
                    cors_origin,
                )
                .await?;
                return Ok(());
            }

            let body = &buf[body_start..body_start + content_length];
            let env: RelayEnvelope = match serde_json::from_slice(body) {
                Ok(e) => e,
                Err(e) => {
                    warn!("rejected malformed relay envelope: {e}");
                    write_json_resp(
                        &mut stream,
                        400,
                        "Bad Request",
                        r#"{"error":"invalid envelope JSON"}"#,
                        cors_origin,
                    )
                    .await?;
                    return Ok(());
                }
            };
            let env_id = env.envelope_id.to_string();
            let s = store.clone();
            let max_per_tag = cfg.max_envelopes_per_tag;
            let max_total_tags = cfg.max_total_tags;
            let max_total_bytes = cfg.max_total_bytes;
            let max_ttl_secs = cfg.max_ttl_secs;
            let res = tokio::task::spawn_blocking(move || {
                s.lock().unwrap_or_else(|e| e.into_inner()).insert(
                    env,
                    now_ms(),
                    max_per_tag,
                    max_total_tags,
                    max_total_bytes,
                    max_ttl_secs,
                )
            })
            .await
            .unwrap_or_else(|e| Err(InsertError::Storage(e.to_string())));

            match res {
                Ok(sequence) => {
                    let resp = serde_json::json!({
                        "accepted": true,
                        "envelope_id": env_id,
                        "sequence": sequence,
                    })
                    .to_string();
                    write_json_resp(&mut stream, 202, "Accepted", &resp, cors_origin).await?;
                }
                Err(InsertError::BadRequest(reason)) => {
                    let resp = serde_json::json!({ "error": reason }).to_string();
                    write_json_resp(&mut stream, 400, "Bad Request", &resp, cors_origin).await?;
                }
                Err(InsertError::Capacity(reason)) => {
                    let resp = serde_json::json!({ "error": reason }).to_string();
                    write_json_resp(&mut stream, 429, "Too Many Requests", &resp, cors_origin)
                        .await?;
                }
                Err(InsertError::Storage(reason)) => {
                    warn!("relay storage error: {reason}");
                    let resp = serde_json::json!({ "error": "storage error" }).to_string();
                    write_json_resp(
                        &mut stream,
                        500,
                        "Internal Server Error",
                        &resp,
                        cors_origin,
                    )
                    .await?;
                }
            }
        }
        ("GET", p) if p.starts_with("/v1/mailboxes/") => {
            let tag_hex = &p["/v1/mailboxes/".len()..];
            let Some(tag) = parse_routing_tag_hex(tag_hex) else {
                write_json_resp(
                    &mut stream,
                    400,
                    "Bad Request",
                    r#"{"error":"invalid routing tag hex"}"#,
                    cors_origin,
                )
                .await?;
                return Ok(());
            };

            let after_seq = match parse_optional_query_u64(query, "after_seq") {
                Ok(v) => v.unwrap_or(0),
                Err(()) => {
                    write_json_resp(
                        &mut stream,
                        400,
                        "Bad Request",
                        r#"{"error":"invalid after_seq"}"#,
                        cors_origin,
                    )
                    .await?;
                    return Ok(());
                }
            };

            let default_limit = cfg.max_envelopes_per_tag.max(1);
            let limit = match parse_optional_query_u64(query, "limit") {
                Ok(Some(0)) | Err(()) => {
                    write_json_resp(
                        &mut stream,
                        400,
                        "Bad Request",
                        r#"{"error":"invalid limit"}"#,
                        cors_origin,
                    )
                    .await?;
                    return Ok(());
                }
                Ok(Some(n)) => usize::try_from(n).unwrap_or(default_limit).min(default_limit),
                Ok(None) => default_limit,
            };

            // Held until the response is written.
            let _query = query_limit.acquire().await;
            let s = store.clone();
            let entries = tokio::task::spawn_blocking(move || {
                s.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .query_mailbox(&tag, after_seq, limit, now_ms())
            })
            .await
            .unwrap_or_default();
            let json = serde_json::to_string(&entries).unwrap_or_else(|_| "[]".into());
            write_json_resp(&mut stream, 200, "OK", &json, cors_origin).await?;
        }
        ("GET", p) if p.starts_with("/v1/envelopes/") => {
            let tag_hex = &p["/v1/envelopes/".len()..];
            let Some(tag) = parse_routing_tag_hex(tag_hex) else {
                write_json_resp(
                    &mut stream,
                    400,
                    "Bad Request",
                    r#"{"error":"invalid routing tag hex"}"#,
                    cors_origin,
                )
                .await?;
                return Ok(());
            };

            let since_ms = parse_query_u64(query, "since_ms").unwrap_or(0);
            // Held until the response is written.
            let _query = query_limit.acquire().await;
            let s = store.clone();
            let list = tokio::task::spawn_blocking(move || {
                s.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .query_legacy(&tag, since_ms, now_ms())
            })
            .await
            .unwrap_or_else(|_| Some(Vec::new()));
            let Some(list) = list else {
                write_json_resp(
                    &mut stream,
                    413,
                    "Payload Too Large",
                    r#"{"error":"too many waiting messages for this endpoint; use /v1/mailboxes"}"#,
                    cors_origin,
                )
                .await?;
                return Ok(());
            };
            let json = serde_json::to_string(&list).unwrap_or_else(|_| "[]".into());
            write_json_resp(&mut stream, 200, "OK", &json, cors_origin).await?;
        }
        _ => {
            write_json_resp(
                &mut stream,
                404,
                "Not Found",
                r#"{"error":"not found"}"#,
                cors_origin,
            )
            .await?;
        }
    }
    Ok(())
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn parse_routing_tag_hex(tag_hex: &str) -> Option<[u8; 32]> {
    if tag_hex.len() != 64 {
        return None;
    }
    let tag_bytes = hex::decode(tag_hex).ok()?;
    let mut tag = [0u8; 32];
    tag.copy_from_slice(&tag_bytes);
    Some(tag)
}

fn parse_query_u64(query: &str, key: &str) -> Option<u64> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return v.parse().ok();
            }
        }
    }
    None
}

fn parse_optional_query_u64(query: &str, key: &str) -> Result<Option<u64>, ()> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return v.parse::<u64>().map(Some).map_err(|_| ());
            }
        }
    }
    Ok(None)
}

async fn write_cors_preflight(stream: &mut TcpStream, allow_origin: &str) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 204 No Content\r\n\
         Access-Control-Allow-Origin: {allow_origin}\r\n\
         Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\
         Access-Control-Allow-Headers: Authorization, Content-Type\r\n\
         Access-Control-Max-Age: 600\r\n\
         Vary: Origin\r\n\
         Content-Length: 0\r\n\
         Connection: close\r\n\r\n"
    );
    write_within_deadline(stream, &[header.as_bytes()]).await
}

/// A client that stops reading must not hold its connection slot or the response.
async fn write_within_deadline(stream: &mut TcpStream, parts: &[&[u8]]) -> std::io::Result<()> {
    tokio::time::timeout(HTTP_WRITE_TIMEOUT, async {
        for part in parts {
            stream.write_all(part).await?;
        }
        stream.flush().await?;
        let _ = stream.shutdown().await;
        Ok(())
    })
    .await
    .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "client stopped reading"))?
}

async fn write_json_resp(
    stream: &mut TcpStream,
    code: u16,
    reason: &str,
    body: &str,
    cors_origin: Option<&str>,
) -> std::io::Result<()> {
    let cors_headers = match cors_origin {
        Some(origin) => format!(
            "Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\n"
        ),
        None => String::new(),
    };
    let header = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\n{cors_headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    write_within_deadline(stream, &[header.as_bytes(), body.as_bytes()]).await
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use tempfile::tempdir;
    use unisync_core::{compute_relay_routing_tag, seal_relay_envelope, RelayClient};
    use unisync_protocol::{
        CircleId, DeviceId, HlcTimestamp, PasteRecord, PasteRepresentation, PasteType, WireMessage,
    };

    fn sample_record(text: &str) -> PasteRecord {
        let bytes = text.as_bytes().to_vec();
        let len = bytes.len() as u64;
        PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: DeviceId([0x11; 16]),
            created_hlc: HlcTimestamp::new(now_ms(), 1, DeviceId([0x11; 16])),
            updated_hlc: HlcTimestamp::new(now_ms(), 1, DeviceId([0x11; 16])),
            copied_hlc: None,
            primary_type: PasteType::Text,
            content_hash: *blake3::hash(&bytes).as_bytes(),
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Text,
                mime_type: "text/plain; charset=utf-8".into(),
                inline_data: Some(bytes),
                blob_ref: None,
                size_bytes: len,
            }],
            source_app_id: None,
            source_app_name: Some("test".into()),
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: vec!["offline".into()],
            ocr_text: None,
            url_title: None,
            total_size_bytes: len,
            expires_at_ms: None,
            relay_seen: vec![DeviceId([0x11; 16])],
            otp_info: None,
        }
    }

    #[tokio::test]
    async fn zero_knowledge_relay_upload_auth_and_decrypt_roundtrip() {
        let token = "secret-relay-token-0123456789".to_string();
        let relay = spawn_relay_server(RelayConfig {
            bind_addr: ([127, 0, 0, 1], 0).into(),
            bearer_token: Some(token.clone()),
            ..Default::default()
        })
        .await
        .expect("spawn relay");

        let base_url = format!("http://{}", relay.local_addr);
        let circle_id = CircleId([0x42; 16]);
        let epoch = 3u64;
        let epoch_key = [0x9Au8; 32];
        let rec = sample_record("Offline encrypted clipboard secret!");

        // 1. Unauthorized client is rejected with 401
        let bad_client = RelayClient::new(&base_url, Some("wrong-token".into()));
        let err = bad_client
            .upload_message(
                circle_id,
                epoch,
                &epoch_key,
                &WireMessage::PushPaste(rec.clone()),
                600,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, unisync_core::RelayError::Status(401)));

        // 2. Authorized sender uploads encrypted envelope
        let client = RelayClient::new(&base_url, Some(token));
        let env = client
            .upload_message(
                circle_id,
                epoch,
                &epoch_key,
                &WireMessage::PushPaste(rec.clone()),
                600,
            )
            .await
            .expect("upload ok");
        let ct_str = String::from_utf8_lossy(&env.ciphertext);
        assert!(!ct_str.contains("Offline encrypted clipboard"));

        // 3. Authorized receiver polls & decrypts exact PasteRecord
        let polled = client
            .poll_messages(circle_id, epoch, &epoch_key, 0)
            .await
            .expect("poll ok");
        assert_eq!(polled.len(), 1);
        match &polled[0].1 {
            WireMessage::PushPaste(got) => {
                assert_eq!(got.id, rec.id);
                assert_eq!(
                    got.plain_text_preview().as_deref(),
                    Some("Offline encrypted clipboard secret!")
                );
            }
            other => panic!("unexpected wire message: {other:?}"),
        }

        // 4. Wrong circle epoch key decrypts 0 messages (AEAD rejects!)
        let wrong_key = [0x01u8; 32];
        let rejected = client
            .poll_messages(circle_id, epoch, &wrong_key, 0)
            .await
            .expect("poll ok");
        assert!(rejected.is_empty());

        relay.shutdown();
    }

    #[tokio::test]
    async fn persistent_relay_survives_restart_evicts_expired_and_loads_legacy_files() {
        let dir = tempdir().unwrap();
        let storage_dir = dir.path().join("relay-data");
        let token = "persist-token-abcdef".to_string();
        let circle_id = CircleId([0x77; 16]);
        let epoch = 5u64;
        let epoch_key = [0x55u8; 32];
        let tag = compute_relay_routing_tag(circle_id, epoch);

        let relay1 = spawn_relay_server(RelayConfig {
            bind_addr: ([127, 0, 0, 1], 0).into(),
            bearer_token: Some(token.clone()),
            storage_dir: Some(storage_dir.clone()),
            ..Default::default()
        })
        .await
        .expect("spawn relay1");

        let client1 = RelayClient::new(format!("http://{}", relay1.local_addr), Some(token.clone()));
        let rec_live = sample_record("Survives relay restart cleanly!");
        let env_live = client1
            .upload_message(
                circle_id,
                epoch,
                &epoch_key,
                &WireMessage::PushPaste(rec_live.clone()),
                3600,
            )
            .await
            .expect("upload live");

        let live_file = envelope_file_path(&storage_dir, &tag, env_live.envelope_id);
        assert!(live_file.exists(), "envelope must be persisted on disk before 202");
        let raw_disk = fs::read_to_string(&live_file).unwrap();
        assert!(!raw_disk.contains("Survives relay restart cleanly!"));

        relay1.shutdown();

        // 1) Legacy raw RelayEnvelope
        let rec_legacy = sample_record("Legacy raw RelayEnvelope on disk");
        let env_legacy = seal_relay_envelope(
            circle_id,
            epoch,
            &epoch_key,
            &WireMessage::PushPaste(rec_legacy.clone()),
            now_ms(),
            3600,
        )
        .unwrap();
        let legacy_file = envelope_file_path(&storage_dir, &tag, env_legacy.envelope_id);
        fs::write(&legacy_file, serde_json::to_vec(&env_legacy).unwrap()).unwrap();

        // 2) Expired persisted envelope
        let rec_expired = sample_record("Expired while relay was down");
        let env_expired = seal_relay_envelope(
            circle_id,
            epoch,
            &epoch_key,
            &WireMessage::PushPaste(rec_expired),
            now_ms().saturating_sub(120_000),
            30,
        )
        .unwrap();
        let expired_file = envelope_file_path(&storage_dir, &tag, env_expired.envelope_id);
        fs::write(&expired_file, serde_json::to_vec(&env_expired).unwrap()).unwrap();

        // 3) Orphaned .tmp and corrupt .json
        let tag_dir = tag_dir_path(&storage_dir, &tag);
        let orphan_tmp = tag_dir.join(".interrupted-write.tmp");
        let corrupt_json = tag_dir.join("corrupt-entry.json");
        fs::write(&orphan_tmp, b"{partial").unwrap();
        fs::write(&corrupt_json, b"not-valid-json").unwrap();

        let relay2 = spawn_relay_server(RelayConfig {
            bind_addr: ([127, 0, 0, 1], 0).into(),
            bearer_token: Some(token.clone()),
            storage_dir: Some(storage_dir.clone()),
            ..Default::default()
        })
        .await
        .expect("spawn relay2");

        assert!(!expired_file.exists(), "expired envelope must be deleted on startup");
        assert!(!orphan_tmp.exists(), "orphan temp file must be removed on startup");

        let client2 = RelayClient::new(format!("http://{}", relay2.local_addr), Some(token));
        let polled = client2
            .poll_messages(circle_id, epoch, &epoch_key, 0)
            .await
            .expect("poll after restart");
        assert_eq!(polled.len(), 2);

        let previews: HashSet<String> = polled
            .iter()
            .filter_map(|(_, msg)| match msg {
                WireMessage::PushPaste(r) => r.plain_text_preview(),
                _ => None,
            })
            .collect();
        assert!(previews.contains("Survives relay restart cleanly!"));
        assert!(previews.contains("Legacy raw RelayEnvelope on disk"));

        // Verify /healthz reports ok/persistent and does NOT leak counts or sequence metadata
        let health: serde_json::Value = reqwest::get(format!("http://{}/healthz", relay2.local_addr))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(health["ok"], true);
        assert_eq!(health["persistent"], true);
        assert!(health.get("stored_envelopes").is_none());
        assert!(health.get("active_routing_tags").is_none());
        assert!(health.get("last_sequence").is_none());

        relay2.shutdown();
    }

    #[tokio::test]
    async fn concurrent_uploads_same_tag_preserve_all_envelopes_across_restart() {
        let dir = tempdir().unwrap();
        let storage_dir = dir.path().join("relay-concurrent");
        let circle_id = CircleId([0x22; 16]);
        let epoch = 1u64;
        let epoch_key = [0x33u8; 32];

        let relay1 = spawn_relay_server(RelayConfig {
            bind_addr: ([127, 0, 0, 1], 0).into(),
            storage_dir: Some(storage_dir.clone()),
            max_envelopes_per_tag: 128,
            ..Default::default()
        })
        .await
        .expect("spawn relay1");

        let base_url = format!("http://{}", relay1.local_addr);
        let mut handles = Vec::new();
        for idx in 0..32usize {
            let url = base_url.clone();
            handles.push(tokio::spawn(async move {
                let client = RelayClient::new(url, None);
                let rec = sample_record(&format!("concurrent-item-{idx}"));
                let env = client
                    .upload_message(
                        circle_id,
                        epoch,
                        &epoch_key,
                        &WireMessage::PushPaste(rec),
                        3600,
                    )
                    .await
                    .expect("concurrent upload must succeed");
                env.envelope_id
            }));
        }

        let mut expected_ids = HashSet::new();
        for h in handles {
            expected_ids.insert(h.await.unwrap());
        }
        assert_eq!(expected_ids.len(), 32);

        let client1 = RelayClient::new(base_url, None);
        let before = client1
            .poll_messages(circle_id, epoch, &epoch_key, 0)
            .await
            .unwrap();
        let before_ids: HashSet<Uuid> = before.iter().map(|(e, _)| e.envelope_id).collect();
        assert_eq!(before_ids, expected_ids);

        relay1.shutdown();

        let relay2 = spawn_relay_server(RelayConfig {
            bind_addr: ([127, 0, 0, 1], 0).into(),
            storage_dir: Some(storage_dir),
            max_envelopes_per_tag: 128,
            ..Default::default()
        })
        .await
        .expect("spawn relay2");

        let client2 = RelayClient::new(format!("http://{}", relay2.local_addr), None);
        let after = client2
            .poll_messages(circle_id, epoch, &epoch_key, 0)
            .await
            .unwrap();
        let after_ids: HashSet<Uuid> = after.iter().map(|(e, _)| e.envelope_id).collect();
        assert_eq!(after_ids, expected_ids);

        relay2.shutdown();
    }

    #[tokio::test]
    async fn ttl_validation_clamping_dedup_and_capacity_enforced_on_disk() {
        let dir = tempdir().unwrap();
        let storage_dir = dir.path().join("relay-caps");
        let circle_id = CircleId([0x88; 16]);
        let epoch = 2u64;
        let epoch_key = [0x99u8; 32];
        let tag = compute_relay_routing_tag(circle_id, epoch);

        let relay1 = spawn_relay_server(RelayConfig {
            bind_addr: ([127, 0, 0, 1], 0).into(),
            storage_dir: Some(storage_dir.clone()),
            max_envelopes_per_tag: 3,
            max_total_tags: 1,
            max_ttl_secs: 120,
            ..Default::default()
        })
        .await
        .expect("spawn relay1");

        let http = reqwest::Client::new();
        let post_url = format!("http://{}/v1/envelopes", relay1.local_addr);

        let zero_ttl = seal_relay_envelope(
            circle_id,
            epoch,
            &epoch_key,
            &WireMessage::PushPaste(sample_record("zero-ttl")),
            now_ms(),
            0,
        )
        .unwrap();
        let resp = http.post(&post_url).json(&zero_ttl).send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 400);

        let expired = seal_relay_envelope(
            circle_id,
            epoch,
            &epoch_key,
            &WireMessage::PushPaste(sample_record("already-expired")),
            now_ms().saturating_sub(60_000),
            10,
        )
        .unwrap();
        let resp = http.post(&post_url).json(&expired).send().await.unwrap();
        assert_eq!(resp.status().as_u16(), 400);

        let base_ts = now_ms();
        let mut envs = Vec::new();
        for i in 0..5u64 {
            let env = seal_relay_envelope(
                circle_id,
                epoch,
                &epoch_key,
                &WireMessage::PushPaste(sample_record(&format!("msg-{i}"))),
                base_ts + i * 10,
                999_999,
            )
            .unwrap();
            let resp = http.post(&post_url).json(&env).send().await.unwrap();
            assert_eq!(resp.status().as_u16(), 202);
            envs.push(env);
        }

        let dup_resp = http.post(&post_url).json(&envs[4]).send().await.unwrap();
        assert_eq!(dup_resp.status().as_u16(), 202);
        let dup_body: serde_json::Value = dup_resp.json().await.unwrap();
        assert_eq!(dup_body["sequence"], 5);

        let other_circle = CircleId([0xAA; 16]);
        let other_env = seal_relay_envelope(
            other_circle,
            1,
            &epoch_key,
            &WireMessage::PushPaste(sample_record("other-circle")),
            base_ts + 100,
            60,
        )
        .unwrap();
        let cap_resp = http.post(&post_url).json(&other_env).send().await.unwrap();
        assert_eq!(cap_resp.status().as_u16(), 429);

        assert!(!envelope_file_path(&storage_dir, &tag, envs[0].envelope_id).exists());
        assert!(!envelope_file_path(&storage_dir, &tag, envs[1].envelope_id).exists());
        assert!(envelope_file_path(&storage_dir, &tag, envs[2].envelope_id).exists());
        assert!(envelope_file_path(&storage_dir, &tag, envs[3].envelope_id).exists());
        assert!(envelope_file_path(&storage_dir, &tag, envs[4].envelope_id).exists());

        relay1.shutdown();

        let relay2 = spawn_relay_server(RelayConfig {
            bind_addr: ([127, 0, 0, 1], 0).into(),
            storage_dir: Some(storage_dir.clone()),
            max_envelopes_per_tag: 3,
            max_total_tags: 1,
            max_ttl_secs: 120,
            ..Default::default()
        })
        .await
        .expect("spawn relay2");

        let client2 = RelayClient::new(format!("http://{}", relay2.local_addr), None);
        let polled = client2
            .poll_messages(circle_id, epoch, &epoch_key, 0)
            .await
            .unwrap();
        assert_eq!(polled.len(), 3);
        let texts: Vec<String> = polled
            .iter()
            .map(|(env, msg)| {
                assert_eq!(env.ttl_secs, 120, "TTL must stay clamped across restart");
                match msg {
                    WireMessage::PushPaste(r) => r.plain_text_preview().unwrap(),
                    _ => panic!("expected PushPaste"),
                }
            })
            .collect();
        assert_eq!(texts, vec!["msg-2", "msg-3", "msg-4"]);

        let filtered = client2
            .poll_messages(circle_id, epoch, &epoch_key, base_ts + 30)
            .await
            .unwrap();
        assert_eq!(filtered.len(), 2);

        let post_url2 = format!("http://{}/v1/envelopes", relay2.local_addr);
        let offline_aged = seal_relay_envelope(
            circle_id,
            epoch,
            &epoch_key,
            &WireMessage::PushPaste(sample_record("offline-aged")),
            base_ts.saturating_sub(1_000),
            120,
        )
        .unwrap();
        let aged_resp = http.post(&post_url2).json(&offline_aged).send().await.unwrap();
        assert_eq!(aged_resp.status().as_u16(), 202);
        let aged_body: serde_json::Value = aged_resp.json().await.unwrap();
        assert_eq!(aged_body["sequence"], 6);
        assert!(!envelope_file_path(&storage_dir, &tag, envs[2].envelope_id).exists());
        assert!(envelope_file_path(&storage_dir, &tag, offline_aged.envelope_id).exists());

        let future_env = seal_relay_envelope(
            circle_id,
            epoch,
            &epoch_key,
            &WireMessage::PushPaste(sample_record("future-skewed")),
            now_ms() + 365 * 24 * 60 * 60 * 1000,
            60,
        )
        .unwrap();
        let fut_resp = http.post(&post_url2).json(&future_env).send().await.unwrap();
        assert_eq!(fut_resp.status().as_u16(), 202);
        let saved_raw =
            fs::read(envelope_file_path(&storage_dir, &tag, future_env.envelope_id)).unwrap();
        let saved_v1: PersistedEnvelopeV1 = serde_json::from_slice(&saved_raw).unwrap();
        assert_eq!(saved_v1.sequence, Some(7));
        assert!(saved_v1.expires_at_ms <= now_ms() + 125_000);

        relay2.shutdown();
    }

    #[tokio::test]
    async fn sequenced_mailbox_endpoint_paginates_enforces_auth_and_survives_restart_and_empty_expiry()
    {
        let dir = tempdir().unwrap();
        let storage_dir = dir.path().join("relay-sequenced");
        let token = "mailbox-seq-token".to_string();
        let circle_id = CircleId([0x5A; 16]);
        let epoch = 4u64;
        let epoch_key = [0x6B; 32];
        let tag = compute_relay_routing_tag(circle_id, epoch);
        let tag_hex = hex::encode(tag);

        let relay1 = spawn_relay_server(RelayConfig {
            bind_addr: ([127, 0, 0, 1], 0).into(),
            bearer_token: Some(token.clone()),
            storage_dir: Some(storage_dir.clone()),
            ..Default::default()
        })
        .await
        .expect("spawn relay1");

        let http = reqwest::Client::new();
        let base1 = format!("http://{}", relay1.local_addr);

        let unauth = http
            .get(format!("{base1}/v1/mailboxes/{tag_hex}?after_seq=0&limit=8"))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status().as_u16(), 401);

        let bad_tag = http
            .get(format!("{base1}/v1/mailboxes/not-a-tag?after_seq=0&limit=8"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        assert_eq!(bad_tag.status().as_u16(), 400);

        let bad_after = http
            .get(format!("{base1}/v1/mailboxes/{tag_hex}?after_seq=abc&limit=8"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        assert_eq!(bad_after.status().as_u16(), 400);

        let bad_limit = http
            .get(format!("{base1}/v1/mailboxes/{tag_hex}?after_seq=0&limit=0"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        assert_eq!(bad_limit.status().as_u16(), 400);

        let base_ts = now_ms();
        let mut uploaded = Vec::new();
        for i in 0..12u64 {
            let ts = if i == 10 {
                base_ts.saturating_sub(5_000)
            } else {
                base_ts + i * 10
            };
            let env = seal_relay_envelope(
                circle_id,
                epoch,
                &epoch_key,
                &WireMessage::PushPaste(sample_record(&format!("seq-item-{i}"))),
                ts,
                3600,
            )
            .unwrap();
            let resp = http
                .post(format!("{base1}/v1/envelopes"))
                .bearer_auth(&token)
                .json(&env)
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status().as_u16(), 202);
            let body: serde_json::Value = resp.json().await.unwrap();
            assert_eq!(body["sequence"], i + 1);
            uploaded.push(env);
        }

        // Another routing tag has its own independent sequence starting at 1 (no cross-circle leak)
        let other_circle = CircleId([0x99; 16]);
        let other_env = seal_relay_envelope(
            other_circle,
            1,
            &epoch_key,
            &WireMessage::PushPaste(sample_record("other-circle-seq")),
            now_ms(),
            3600,
        )
        .unwrap();
        let other_resp: serde_json::Value = http
            .post(format!("{base1}/v1/envelopes"))
            .bearer_auth(&token)
            .json(&other_env)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(other_resp["sequence"], 1);

        let dup = http
            .post(format!("{base1}/v1/envelopes"))
            .bearer_auth(&token)
            .json(&uploaded[2])
            .send()
            .await
            .unwrap();
        assert_eq!(dup.status().as_u16(), 202);
        let dup_body: serde_json::Value = dup.json().await.unwrap();
        assert_eq!(dup_body["sequence"], 3);

        let page1: Vec<MailboxEntry> = http
            .get(format!("{base1}/v1/mailboxes/{tag_hex}?after_seq=0&limit=8"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(page1.len(), 8);
        assert_eq!(
            page1.iter().map(|e| e.sequence).collect::<Vec<_>>(),
            vec![1, 2, 3, 4, 5, 6, 7, 8]
        );

        let page2: Vec<MailboxEntry> = http
            .get(format!("{base1}/v1/mailboxes/{tag_hex}?after_seq=8&limit=8"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(page2.len(), 4);
        assert_eq!(
            page2.iter().map(|e| e.sequence).collect::<Vec<_>>(),
            vec![9, 10, 11, 12]
        );

        relay1.shutdown();

        for env in &uploaded {
            let p = envelope_file_path(&storage_dir, &tag, env.envelope_id);
            let mut v1: PersistedEnvelopeV1 =
                serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
            v1.expires_at_ms = base_ts.saturating_sub(1_000);
            fs::write(&p, serde_json::to_vec(&v1).unwrap()).unwrap();
        }

        let relay2 = spawn_relay_server(RelayConfig {
            bind_addr: ([127, 0, 0, 1], 0).into(),
            bearer_token: Some(token.clone()),
            storage_dir: Some(storage_dir.clone()),
            ..Default::default()
        })
        .await
        .expect("spawn relay2");
        let base2 = format!("http://{}", relay2.local_addr);

        let after_restart_env = seal_relay_envelope(
            circle_id,
            epoch,
            &epoch_key,
            &WireMessage::PushPaste(sample_record("post-empty-restart")),
            now_ms(),
            3600,
        )
        .unwrap();
        let post2 = http
            .post(format!("{base2}/v1/envelopes"))
            .bearer_auth(&token)
            .json(&after_restart_env)
            .send()
            .await
            .unwrap();
        assert_eq!(post2.status().as_u16(), 202);
        let post2_body: serde_json::Value = post2.json().await.unwrap();
        assert_eq!(post2_body["sequence"], 13);

        let resumed: Vec<MailboxEntry> = http
            .get(format!("{base2}/v1/mailboxes/{tag_hex}?after_seq=12&limit=8"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(resumed.len(), 1);
        assert_eq!(resumed[0].sequence, 13);

        relay2.shutdown();
    }

    #[tokio::test]
    async fn enforces_pre_body_auth_cors_rate_limit_and_memory_cap() {
        // Empty bearer token is rejected at startup
        assert!(spawn_relay_server(RelayConfig {
            bind_addr: ([127, 0, 0, 1], 0).into(),
            bearer_token: Some("   ".into()),
            ..Default::default()
        })
        .await
        .is_err());

        let relay = spawn_relay_server(RelayConfig {
            bind_addr: ([127, 0, 0, 1], 0).into(),
            bearer_token: Some("top-secret-token".into()),
            max_total_bytes: 512,
            rate_limit_per_ip_per_min: 10,
            allowed_origins: vec!["https://app.unisync.org".into()],
            ..Default::default()
        })
        .await
        .unwrap();

        let addr = relay.local_addr;

        // 1. CORS preflight succeeds for allowed origin and rejects disallowed origin
        let http = reqwest::Client::new();
        let ok_preflight = http
            .request(reqwest::Method::OPTIONS, format!("http://{addr}/v1/envelopes"))
            .header("Origin", "https://app.unisync.org")
            .send()
            .await
            .unwrap();
        assert_eq!(ok_preflight.status().as_u16(), 204);
        assert_eq!(
            ok_preflight
                .headers()
                .get("access-control-allow-origin")
                .and_then(|v| v.to_str().ok()),
            Some("https://app.unisync.org")
        );

        let bad_preflight = http
            .request(reqwest::Method::OPTIONS, format!("http://{addr}/v1/envelopes"))
            .header("Origin", "https://evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_preflight.status().as_u16(), 403);

        // 2. Unauthenticated huge Content-Length is rejected with 401 BEFORE reading body
        let mut raw = TcpStream::connect(addr).await.unwrap();
        raw.write_all(
            b"POST /v1/envelopes HTTP/1.1\r\nHost: localhost\r\nContent-Length: 99999999\r\n\r\n",
        )
        .await
        .unwrap();
        let mut resp = Vec::new();
        raw.read_to_end(&mut resp).await.unwrap();
        let resp_str = String::from_utf8_lossy(&resp);
        assert!(
            resp_str.starts_with("HTTP/1.1 401 Unauthorized"),
            "got: {resp_str}"
        );

        // 3. Duplicate Content-Length and Transfer-Encoding rejected with 400
        let mut dup_cl = TcpStream::connect(addr).await.unwrap();
        dup_cl
            .write_all(
                b"POST /v1/envelopes HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
            )
            .await
            .unwrap();
        let mut resp = Vec::new();
        dup_cl.read_to_end(&mut resp).await.unwrap();
        assert!(String::from_utf8_lossy(&resp).starts_with("HTTP/1.1 400 Bad Request"));

        let mut chunked = TcpStream::connect(addr).await.unwrap();
        chunked
            .write_all(
                b"POST /v1/envelopes HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            )
            .await
            .unwrap();
        let mut resp = Vec::new();
        chunked.read_to_end(&mut resp).await.unwrap();
        assert!(String::from_utf8_lossy(&resp).starts_with("HTTP/1.1 400 Bad Request"));

        // 4. Global memory cap enforces 429
        let big_env = seal_relay_envelope(
            CircleId([0x12; 16]),
            1,
            &[0x34; 32],
            &WireMessage::PushPaste(sample_record(&"A".repeat(1024))),
            now_ms(),
            60,
        )
        .unwrap();
        let mem_resp = http
            .post(format!("http://{addr}/v1/envelopes"))
            .bearer_auth("top-secret-token")
            .json(&big_env)
            .send()
            .await
            .unwrap();
        assert_eq!(mem_resp.status().as_u16(), 429);

        // 5. Rate limiter kicks in after 10 requests
        let mut saw_429 = false;
        for _ in 0..10 {
            let r = http.get(format!("http://{addr}/healthz")).send().await.unwrap();
            if r.status().as_u16() == 429 {
                saw_429 = true;
                break;
            }
        }
        assert!(saw_429, "expected per-IP rate limiter to return 429");

        relay.shutdown();
    }

    #[test]
    fn inactive_tag_sequences_are_bounded_and_preserve_monotonic_floor() {
        let mut store = MailboxStore::open(None, 1_000, 8, 60).unwrap();
        let epoch_key = [0x44; 32];
        let mut t = 1_000u64;
        for i in 1u8..=12 {
            let env = seal_relay_envelope(
                CircleId([i; 16]),
                1,
                &epoch_key,
                &WireMessage::PushPaste(sample_record(&format!("rot-{i}"))),
                t,
                1, // expires after 1s
            )
            .unwrap();
            let seq = store.insert(env, t, 8, 2, 1024 * 1024, 60).unwrap();
            assert!(seq >= 1);
            // Expire all active buckets before the next rotating tag
            t += 5_000;
            store.evict_expired(t).unwrap();
        }
        // Cap is max_total_tags * 4 = 8; inactive tags were evicted into legacy_global_floor
        assert!(store.tag_sequences.len() <= 8, "len={}", store.tag_sequences.len());
        assert!(store.legacy_global_floor >= 1);
        // Re-using an evicted tag still advances strictly past legacy_global_floor
        let reuse = seal_relay_envelope(
            CircleId([1; 16]),
            1,
            &epoch_key,
            &WireMessage::PushPaste(sample_record("reuse-after-evict")),
            t,
            60,
        )
        .unwrap();
        let next_seq = store.insert(reuse, t, 8, 2, 1024 * 1024, 60).unwrap();
        assert!(next_seq > store.legacy_global_floor);
    }

    #[test]
    fn persisted_sequence_state_fails_closed_except_when_absent() {
        let dir = tempdir().unwrap();
        let path = state_file_path(dir.path());
        assert_eq!(
            load_persisted_state(dir.path()).unwrap(),
            (0, HashMap::new())
        );
        for bad in [
            "broken",
            r#"{"schema_version":2}"#,
            r#"{"schema_version":2,"legacy_global_floor":0,"tag_sequences":{"bad":12}}"#,
            r#"{"schema_version":1,"last_sequence":18446744073709551615}"#,
        ] {
            fs::write(&path, bad).unwrap();
            assert_eq!(
                load_persisted_state(dir.path()).unwrap_err().kind(),
                std::io::ErrorKind::InvalidData
            );
        }
        fs::write(&path, r#"{"schema_version":1,"last_sequence":42}"#).unwrap();
        assert_eq!(load_persisted_state(dir.path()).unwrap().0, 42);
    }

    #[test]
    #[cfg(unix)]
    fn nested_storage_root_syncs_each_new_entry_and_propagates_failure() {
        let dir = tempdir().unwrap();
        let base = std::path::absolute(dir.path()).unwrap();
        let root = base.join("a/b/relay");
        let mut synced = Vec::new();
        create_storage_root(&root, |parent| {
            synced.push(parent.to_owned());
            sync_directory(parent)
        })
        .unwrap();
        assert_eq!(synced, [base.clone(), base.join("a"), base.join("a/b")]);
        create_storage_root(&root, |_| panic!("existing directories need no creation")).unwrap();

        let failed = root.join("new/store");
        FAIL_NEXT_SYNC.set(true);
        let result = MailboxStore::open(Some(failed.clone()), 1000, 8, 60);
        assert!(
            matches!(result, Err(e) if e.to_string().contains("injected directory sync failure"))
        );
        assert!(!root.join("new").exists());
        MailboxStore::open(Some(failed.clone()), 1000, 8, 60).unwrap();
        assert!(envelopes_root(&failed).is_dir());
    }

    #[test]
    fn uncertain_envelope_rename_never_reuses_its_sequence() {
        let dir = tempdir().unwrap();
        let mut store = MailboxStore::open(Some(dir.path().to_owned()), 1000, 8, 60).unwrap();
        let envelope = |name| seal_relay_envelope(
            CircleId([0x19; 16]), 2, &[0x39; 32],
            &WireMessage::PushPaste(sample_record(name)), 1000, 60,
        ).unwrap();
        FAIL_NEXT_SYNC.set(true);
        assert!(matches!(store.insert(envelope("first"), 1000, 8, 4, 1 << 20, 60),
                         Err(InsertError::Storage(_))));
        assert!(store.buckets.is_empty());
        assert_eq!(store.insert(envelope("second"), 1000, 8, 4, 1 << 20, 60).unwrap(), 2);
        drop(store);
        let mut store = MailboxStore::open(Some(dir.path().to_owned()), 1000, 8, 60).unwrap();
        assert_eq!(store.insert(envelope("third"), 1000, 8, 4, 1 << 20, 60).unwrap(), 3);
    }

    #[test]
    fn state_flush_failure_aborts_envelope_deletion_and_prevents_sequence_regression() {
        let dir = tempdir().unwrap();
        let storage_dir = dir.path().join("relay-state-flush-fail");
        let circle_id = CircleId([0x7E; 16]);
        let epoch = 2u64;
        let epoch_key = [0x91; 32];
        let tag = compute_relay_routing_tag(circle_id, epoch);
        let t0 = 10_000u64;

        let mut store = MailboxStore::open(Some(storage_dir.clone()), t0, 2, 60).unwrap();
        let env1 = seal_relay_envelope(
            circle_id,
            epoch,
            &epoch_key,
            &WireMessage::PushPaste(sample_record("flush-guard-1")),
            t0,
            10, // expires at t0 + 10_000
        )
        .unwrap();
        let env2 = seal_relay_envelope(
            circle_id,
            epoch,
            &epoch_key,
            &WireMessage::PushPaste(sample_record("flush-guard-2")),
            t0 + 100,
            10, // expires at t0 + 10_100
        )
        .unwrap();
        let path1 = envelope_file_path(&storage_dir, &tag, env1.envelope_id);
        let path2 = envelope_file_path(&storage_dir, &tag, env2.envelope_id);

        assert_eq!(store.insert(env1, t0, 2, 8, 1024 * 1024, 60).unwrap(), 1);
        assert_eq!(
            store.insert(env2, t0 + 100, 2, 8, 1024 * 1024, 60).unwrap(),
            2
        );
        assert!(store.state_dirty);
        assert!(path1.is_file());
        assert!(path2.is_file());

        // Fail after rename, when a missing directory sync would be easy to
        // mistake for a successful commit. Keep both high-water witnesses.
        FAIL_NEXT_SYNC.set(true);
        assert!(store.evict_expired(t0 + 20_000).is_err());
        assert!(store.state_dirty);
        assert_eq!(store.buckets[&tag].len(), 2);
        assert!(path1.is_file() && path2.is_file());

        // Obstruct atomic replacement of `state.json` with a directory so `persist_state_atomic`
        // deterministically fails with an OS I/O error on both Windows and Unix.
        let state_path = state_file_path(&storage_dir);
        let _ = fs::remove_file(&state_path);
        fs::create_dir(&state_path).unwrap();

        // 1. FIFO overflow insert (max_per_tag = 2) must fail and NOT delete env1 or env2.
        let env_fifo = seal_relay_envelope(
            circle_id,
            epoch,
            &epoch_key,
            &WireMessage::PushPaste(sample_record("flush-guard-fifo")),
            t0 + 200,
            60,
        )
        .unwrap();
        let fifo_err = store
            .insert(env_fifo, t0 + 200, 2, 8, 1024 * 1024, 60)
            .unwrap_err();
        assert!(matches!(fifo_err, InsertError::Storage(_)));
        assert!(path1.is_file(), "FIFO flush failure must not delete env1");
        assert!(path2.is_file(), "FIFO flush failure must not delete env2");

        // 2. Expiration cleanup via `evict_expired` must fail and NOT delete expired files.
        let expired_now = t0 + 20_000;
        assert!(store.evict_expired(expired_now).is_err());
        assert!(store.state_dirty);
        assert!(path1.is_file(), "evict_expired flush failure must not delete env1");
        assert!(path2.is_file(), "evict_expired flush failure must not delete env2");

        // 3. `query_mailbox` and `query_legacy` filter expired items from results but MUST NOT
        //    delete envelope files on disk when `state.json` flush fails.
        assert!(store.query_mailbox(&tag, 0, 10, expired_now).is_empty());
        assert!(store.query_legacy(&tag, 0, expired_now).unwrap().is_empty());
        assert!(path1.is_file(), "query flush failure must not delete env1");
        assert!(path2.is_file(), "query flush failure must not delete env2");

        // 4. `insert` encountering expired envelopes in the tag must abort with Storage error
        //    before deleting any expired envelope files.
        let env_after_exp = seal_relay_envelope(
            circle_id,
            epoch,
            &epoch_key,
            &WireMessage::PushPaste(sample_record("flush-guard-after-exp")),
            expired_now,
            60,
        )
        .unwrap();
        let exp_insert_err = store
            .insert(env_after_exp.clone(), expired_now, 2, 8, 1024 * 1024, 60)
            .unwrap_err();
        assert!(matches!(exp_insert_err, InsertError::Storage(_)));
        assert!(path1.is_file(), "insert expiry flush failure must not delete env1");
        assert!(path2.is_file(), "insert expiry flush failure must not delete env2");

        // 5. Simulate process crash + storage recovery: remove the `state.json` obstruction and
        //    reopen from disk. Because env1 & env2 were preserved, recovery restores sequence
        //    floor = 2 into `state.json`, cleans up expired files safely, and next seq MUST be 3!
        drop(store);
        assert!(MailboxStore::open(Some(storage_dir.clone()), expired_now, 2, 60).is_err());
        assert!(path1.is_file() && path2.is_file());
        fs::remove_dir(&state_path).unwrap();

        let mut reopened =
            MailboxStore::open(Some(storage_dir.clone()), expired_now, 2, 60).unwrap();
        assert!(state_path.is_file(), "reopen must durably flush state.json");
        assert!(
            !path1.exists() && !path2.exists(),
            "expired envelopes may be cleaned up only after state.json is persisted"
        );
        let next_seq = reopened
            .insert(env_after_exp, expired_now, 2, 8, 1024 * 1024, 60)
            .unwrap();
        assert_eq!(
            next_seq, 3,
            "sequence floor must never regress or repeat after failed state flush + restart"
        );
    }

    fn sized_envelope(tag: [u8; 32], created_at_ms: u64, bytes: usize) -> RelayEnvelope {
        RelayEnvelope {
            envelope_id: Uuid::new_v4(),
            circle_routing_tag: tag,
            epoch: 0,
            nonce: [0; 24],
            ciphertext: vec![255; bytes],
            created_at_ms,
            ttl_secs: 3600,
        }
    }

    #[test]
    fn query_responses_are_limited_by_size_and_continue_where_they_stopped() {
        let now = now_ms();
        let mut store = MailboxStore::open(None, now, 256, 604_800).unwrap();
        let tag = [7; 32];
        let limit = RelayConfig::default().max_total_bytes;
        for index in 0..30 {
            let envelope = sized_envelope(tag, now + index, 500_000);
            store.insert(envelope, now, 256, 10, limit, 604_800).unwrap();
        }
        let mut after = 0;
        let mut seen = 0;
        loop {
            let page = store.query_mailbox(&tag, after, 256, now);
            let Some(last) = page.last() else { break };
            assert!(serde_json::to_string(&page).unwrap().len() <= MAX_QUERY_RESPONSE_BYTES);
            assert_eq!(page[0].sequence, after + 1, "no entry is skipped");
            seen += page.len();
            after = last.sequence;
        }
        assert_eq!(seen, 30);

        // Without sequence numbers a partial answer would hide the newer messages.
        assert!(store.query_legacy(&tag, 0, now).is_none());
        let newest = store.query_legacy(&tag, now + 26, now).unwrap();
        assert_eq!(newest.len(), 4, "a complete answer that fits is returned");
        assert_eq!(newest[3].created_at_ms, now + 29);
    }

    #[test]
    fn one_ipv6_network_shares_its_limits_and_a_full_table_keeps_recent_clients() {
        let limiter = IpRateLimiter::new(2);
        let v6 = |tail: u32| -> IpAddr { format!("2001:db8:0:1::{tail:x}").parse().unwrap() };
        assert!(limiter.allow(v6(1)) && limiter.allow(v6(2)));
        assert!(!limiter.allow(v6(3)));
        assert!(limiter.allow("2001:db8:0:2::1".parse().unwrap()));

        for n in 0..MAX_RATE_LIMIT_IPS as u32 {
            limiter.allow(IpAddr::V4((0x0a00_0000 + n).into()));
        }
        let recent = IpAddr::V4((0x0a00_0000 + MAX_RATE_LIMIT_IPS as u32 - 1).into());
        assert!(limiter.allow(recent));
        limiter.allow("192.0.2.1".parse().unwrap());
        assert!(!limiter.allow(recent), "a recent client keeps its count");

        let counter = Arc::new(ConnectionCounter {
            max: 2,
            open: Mutex::new(HashMap::new()),
        });
        let held = (counter.admit(v6(1)).unwrap(), counter.admit(v6(2)).unwrap());
        assert!(counter.admit(v6(3)).is_none());
        drop(held);
        assert!(counter.admit(v6(3)).is_some());
    }

    #[tokio::test]
    async fn serving_other_machines_needs_a_token_or_an_explicit_choice() {
        let open = RelayConfig {
            bind_addr: "0.0.0.0:0".parse().unwrap(),
            ..Default::default()
        };
        let Err(error) = spawn_relay_server(open.clone()).await else {
            panic!("an open relay must not start by default");
        };
        assert!(error.to_string().contains("--token"));
        for config in [
            RelayConfig { allow_open: true, ..open.clone() },
            RelayConfig { bearer_token: Some("secret".into()), ..open.clone() },
            RelayConfig { bind_addr: "127.0.0.1:0".parse().unwrap(), ..open },
        ] {
            spawn_relay_server(config).await.unwrap().shutdown();
        }
    }
}
