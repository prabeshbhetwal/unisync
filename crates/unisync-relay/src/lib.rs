//! Tier 4 Zero-Knowledge Offline Mailbox Relay for UniSync.
//!
//! Stores strictly opaque, client-encrypted `RelayEnvelope` blobs keyed by a blind
//! 32-byte `circle_routing_tag` (`BLAKE3(circle_id || epoch)`). The server cannot
//! decrypt clipboard payloads, filenames, device names, or source applications, and
//! enforces strict size caps, per-circle queue caps, automatic TTL expiration, and
//! crash-safe atomic on-disk persistence across restarts.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use tracing::{debug, info, warn};
use unisync_protocol::RelayEnvelope;
use uuid::Uuid;

/// Maximum serialized JSON envelope body accepted by POST /v1/envelopes (2 MiB).
pub const MAX_ENVELOPE_BODY_BYTES: usize = 2 * 1024 * 1024;
/// Maximum HTTP header block size (16 KiB).
const MAX_HEADER_BYTES: usize = 16 * 1024;
/// Timeout for reading a full HTTP request on a single connection.
const HTTP_READ_TIMEOUT: Duration = Duration::from_secs(15);
/// Schema version for on-disk envelope metadata wrappers.
const DISK_SCHEMA_VERSION: u32 = 1;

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

/// Durable high-water sequence state persisted at `<storage_dir>/state.json`
/// so sequence allocation stays strictly monotonic across restarts AND when all
/// envelopes expire and leave the mailbox completely empty.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct MailboxStateV1 {
    schema_version: u32,
    last_sequence: u64,
}

/// Self-describing on-disk format wrapping an opaque `RelayEnvelope` alongside
/// its durable sequence number and server-clamped expiration deadline. Both
/// pre-sequence v1 files and raw `RelayEnvelope` files written by older tools
/// are also loaded seamlessly for backward compatibility.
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
    last_sequence: u64,
    buckets: HashMap<[u8; 32], Vec<StoredEnvelope>>,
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

fn write_atomic_file(dir: &Path, tmp_name: &str, final_path: &Path, payload: &[u8]) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let tmp_path = dir.join(tmp_name);
    {
        let mut f = File::create(&tmp_path)?;
        f.write_all(payload)?;
        f.sync_all()?;
    }

    if let Err(err) = fs::rename(&tmp_path, final_path) {
        // On Windows, `rename` fails if the target already exists (e.g. crash recovery / state overwrite).
        if final_path.exists() {
            let _ = fs::remove_file(final_path);
            fs::rename(&tmp_path, final_path).inspect_err(|_| {
                let _ = fs::remove_file(&tmp_path);
            })?;
        } else {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
    }

    #[cfg(unix)]
    {
        if let Ok(d) = File::open(dir) {
            let _ = d.sync_all();
        }
    }

    Ok(())
}

fn persist_state_atomic(storage_dir: &Path, last_sequence: u64) -> std::io::Result<()> {
    let state = MailboxStateV1 {
        schema_version: DISK_SCHEMA_VERSION,
        last_sequence,
    };
    let payload = serde_json::to_vec(&state)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp_name = format!(".state.{}.tmp", std::process::id());
    write_atomic_file(storage_dir, &tmp_name, &state_file_path(storage_dir), &payload)
}

fn load_persisted_state(storage_dir: &Path) -> u64 {
    let path = state_file_path(storage_dir);
    let Ok(bytes) = fs::read(&path) else {
        return 0;
    };
    match serde_json::from_slice::<MailboxStateV1>(&bytes) {
        Ok(state)
            if state.schema_version == DISK_SCHEMA_VERSION && state.last_sequence <= MAX_SEQUENCE =>
        {
            state.last_sequence
        }
        Ok(_) => {
            warn!("ignoring out-of-range relay state file {}", path.display());
            0
        }
        Err(err) => {
            warn!("ignoring corrupt relay state file {}: {err}", path.display());
            0
        }
    }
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
            warn!("failed deleting expired/evicted relay file {}: {err}", path.display());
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
    let tmp_name = format!(
        ".{}.{}.tmp",
        stored.envelope.envelope_id,
        std::process::id()
    );

    let persisted = PersistedEnvelopeV1 {
        schema_version: DISK_SCHEMA_VERSION,
        sequence: Some(stored.sequence),
        stored_at_ms: now_ms,
        expires_at_ms: stored.expires_at_ms,
        envelope: stored.envelope.clone(),
    };
    let payload = serde_json::to_vec(&persisted)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

    write_atomic_file(&dir, &tmp_name, &final_path, &payload)?;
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
            last_sequence: 0,
            buckets: HashMap::new(),
        };

        let Some(root) = storage_dir else {
            return Ok(store);
        };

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

        let persisted_state_seq = load_persisted_state(&root);
        let mut high_water = persisted_state_seq;
        let mut used_sequences: HashSet<u64> = HashSet::new();
        let mut sequenced_by_tag: HashMap<[u8; 32], Vec<StoredEnvelope>> = HashMap::new();
        let mut seen_ids_by_tag: HashMap<[u8; 32], HashSet<Uuid>> = HashMap::new();
        let mut unsequenced: Vec<DecodedDiskEnvelope> = Vec::new();
        let mut scanned_tags: Vec<[u8; 32]> = Vec::new();

        for entry in fs::read_dir(&env_root)? {
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let Ok(tag_bytes) = hex::decode(name) else {
                continue;
            };
            if tag_bytes.len() != 32 {
                continue;
            }
            let mut tag = [0u8; 32];
            tag.copy_from_slice(&tag_bytes);
            scanned_tags.push(tag);

            let Ok(files) = fs::read_dir(&path) else {
                continue;
            };
            for file_entry in files {
                let Ok(file_entry) = file_entry else { continue };
                let file_path = file_entry.path();
                if !file_path.is_file() {
                    continue;
                }
                let file_name = file_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("");
                // Clean up orphaned temporary files from interrupted writes
                if file_name.ends_with(".tmp") {
                    let _ = fs::remove_file(&file_path);
                    continue;
                }
                if !file_name.ends_with(".json") {
                    continue;
                }
                let Ok(raw) = fs::read(&file_path) else {
                    warn!("failed reading persisted relay envelope {}", file_path.display());
                    continue;
                };
                let Some(decoded) =
                    decode_persisted_file(&raw, &tag, &file_path, now_ms, max_ttl_secs)
                else {
                    warn!("skipping unreadable/corrupt relay file {}", file_path.display());
                    continue;
                };
                if decoded.expires_at_ms <= now_ms {
                    let _ = fs::remove_file(&file_path);
                    continue;
                }
                let seen_ids = seen_ids_by_tag.entry(tag).or_default();
                if !seen_ids.insert(decoded.envelope.envelope_id) {
                    continue;
                }

                if let Some(seq) = decoded.sequence {
                    if used_sequences.insert(seq) {
                        high_water = high_water.max(seq);
                        sequenced_by_tag.entry(tag).or_default().push(StoredEnvelope {
                            sequence: seq,
                            envelope: decoded.envelope,
                            expires_at_ms: decoded.expires_at_ms,
                            disk_path: Some(decoded.disk_path),
                        });
                        continue;
                    }
                }
                unsequenced.push(decoded);
            }
        }

        // Assign durable monotonic sequences to legacy/unsequenced envelopes in chronological order.
        unsequenced.sort_by(|a, b| {
            a.envelope
                .created_at_ms
                .cmp(&b.envelope.created_at_ms)
                .then_with(|| a.envelope.envelope_id.cmp(&b.envelope.envelope_id))
        });
        for item in unsequenced {
            let Some(next_seq) = high_water.checked_add(1).filter(|&s| s <= MAX_SEQUENCE) else {
                warn!("relay sequence range exhausted during legacy migration");
                break;
            };
            high_water = next_seq;
            used_sequences.insert(next_seq);
            let old_path = item.disk_path;
            let mut stored = StoredEnvelope {
                sequence: next_seq,
                envelope: item.envelope,
                expires_at_ms: item.expires_at_ms,
                disk_path: Some(old_path.clone()),
            };
            // Persist migrated envelope with its assigned sequence so restarts keep identical IDs.
            if let Ok(new_path) = persist_envelope_atomic(&root, &stored, now_ms) {
                if new_path != old_path {
                    let _ = fs::remove_file(&old_path);
                }
                stored.disk_path = Some(new_path);
            }
            let tag = stored.envelope.circle_routing_tag;
            sequenced_by_tag.entry(tag).or_default().push(stored);
        }

        store.last_sequence = high_water;
        if high_water > persisted_state_seq || (!state_file_path(&root).exists() && high_water > 0) {
            persist_state_atomic(&root, high_water)?;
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
                store.buckets.insert(tag, loaded);
            }
        }

        Ok(store)
    }

    fn is_persistent(&self) -> bool {
        self.storage_dir.is_some()
    }

    fn insert(
        &mut self,
        mut env: RelayEnvelope,
        now_ms: u64,
        max_per_tag: usize,
        max_total_tags: usize,
        max_ttl_secs: u64,
    ) -> Result<u64, InsertError> {
        if max_per_tag == 0 || max_total_tags == 0 {
            return Err(InsertError::Capacity("relay capacity reached"));
        }
        if env.ttl_secs == 0 {
            return Err(InsertError::BadRequest("envelope TTL must be > 0"));
        }
        if env.ciphertext.is_empty() {
            return Err(InsertError::BadRequest("envelope ciphertext must not be empty"));
        }
        if env.ttl_secs > max_ttl_secs {
            env.ttl_secs = max_ttl_secs;
        }
        let expires_at_ms = compute_effective_expires_at_ms(&env, now_ms, max_ttl_secs);
        if expires_at_ms <= now_ms {
            return Err(InsertError::BadRequest("envelope already expired"));
        }

        let tag = env.circle_routing_tag;

        // First evict expired entries in the target tag (or across all tags if tag cap reached).
        if let Some(bucket) = self.buckets.get_mut(&tag) {
            let root = self.storage_dir.clone();
            bucket.retain(|item| {
                let alive = item.expires_at_ms > now_ms;
                if !alive {
                    if let Some(ref r) = root {
                        remove_stored_file(r, item);
                    }
                }
                alive
            });
            if bucket.is_empty() {
                self.buckets.remove(&tag);
                if let Some(ref r) = self.storage_dir {
                    cleanup_empty_tag_dir(r, &tag);
                }
            }
        }

        if !self.buckets.contains_key(&tag) && self.buckets.len() >= max_total_tags {
            self.evict_expired(now_ms);
            if self.buckets.len() >= max_total_tags {
                return Err(InsertError::Capacity("relay capacity reached"));
            }
        }

        // Idempotent deduplication by envelope_id: preserve original sequence.
        if let Some(bucket) = self.buckets.get(&tag) {
            if let Some(existing) = bucket.iter().find(|e| e.envelope.envelope_id == env.envelope_id)
            {
                return Ok(existing.sequence);
            }
        }

        let next_seq = self
            .last_sequence
            .checked_add(1)
            .filter(|&s| s <= MAX_SEQUENCE)
            .ok_or_else(|| InsertError::Storage("mailbox sequence exhausted".into()))?;

        let mut stored = StoredEnvelope {
            sequence: next_seq,
            envelope: env,
            expires_at_ms,
            disk_path: None,
        };

        // Durably commit state high-water + envelope to disk BEFORE mutating in-memory
        // state or returning 202 Accepted. Writing state.json first guarantees that even
        // an interrupted envelope write can never reuse a sequence number after restart.
        if let Some(ref root) = self.storage_dir {
            persist_state_atomic(root, next_seq)
                .map_err(|e| InsertError::Storage(format!("failed persisting state: {e}")))?;
            self.last_sequence = next_seq;
            let written_path = persist_envelope_atomic(root, &stored, now_ms)
                .map_err(|e| InsertError::Storage(format!("failed persisting envelope: {e}")))?;
            stored.disk_path = Some(written_path);
        } else {
            self.last_sequence = next_seq;
        }

        let root = self.storage_dir.clone();
        let bucket = self.buckets.entry(tag).or_default();
        // `next_seq` is strictly greater than all existing sequences, preserving ascending order.
        bucket.push(stored);

        if bucket.len() > max_per_tag {
            let overflow = bucket.len() - max_per_tag;
            for dropped in bucket.drain(0..overflow) {
                if let Some(ref r) = root {
                    remove_stored_file(r, &dropped);
                }
            }
        }

        Ok(next_seq)
    }

    fn query_legacy(&mut self, tag: &[u8; 32], since_ms: u64, now_ms: u64) -> Vec<RelayEnvelope> {
        let root = self.storage_dir.clone();
        let Some(bucket) = self.buckets.get_mut(tag) else {
            return Vec::new();
        };
        bucket.retain(|item| {
            let alive = item.expires_at_ms > now_ms;
            if !alive {
                if let Some(ref r) = root {
                    remove_stored_file(r, item);
                }
            }
            alive
        });
        let mut res: Vec<RelayEnvelope> = bucket
            .iter()
            .filter(|e| e.envelope.created_at_ms >= since_ms)
            .map(|e| e.envelope.clone())
            .collect();
        res.sort_by(|a, b| {
            a.created_at_ms
                .cmp(&b.created_at_ms)
                .then_with(|| a.envelope_id.cmp(&b.envelope_id))
        });
        if bucket.is_empty() {
            self.buckets.remove(tag);
            if let Some(ref r) = root {
                cleanup_empty_tag_dir(r, tag);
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
        let root = self.storage_dir.clone();
        let Some(bucket) = self.buckets.get_mut(tag) else {
            return Vec::new();
        };
        bucket.retain(|item| {
            let alive = item.expires_at_ms > now_ms;
            if !alive {
                if let Some(ref r) = root {
                    remove_stored_file(r, item);
                }
            }
            alive
        });
        let res: Vec<MailboxEntry> = bucket
            .iter()
            .filter(|item| item.sequence > after_seq)
            .take(limit)
            .map(|item| MailboxEntry {
                sequence: item.sequence,
                envelope: item.envelope.clone(),
            })
            .collect();
        if bucket.is_empty() {
            self.buckets.remove(tag);
            if let Some(ref r) = root {
                cleanup_empty_tag_dir(r, tag);
            }
        }
        res
    }

    fn evict_expired(&mut self, now_ms: u64) -> usize {
        let root = self.storage_dir.clone();
        let mut removed = 0usize;
        self.buckets.retain(|tag, bucket| {
            let before = bucket.len();
            bucket.retain(|item| {
                let alive = item.expires_at_ms > now_ms;
                if !alive {
                    if let Some(ref r) = root {
                        remove_stored_file(r, item);
                    }
                }
                alive
            });
            removed += before - bucket.len();
            if bucket.is_empty() {
                if let Some(ref r) = root {
                    cleanup_empty_tag_dir(r, tag);
                }
                false
            } else {
                true
            }
        });
        removed
    }

    fn stats(&self) -> (usize, usize, u64) {
        let total: usize = self.buckets.values().map(|q| q.len()).sum();
        (self.buckets.len(), total, self.last_sequence)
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
                        let removed = tokio::task::spawn_blocking(move || {
                            s.lock().expect("store").evict_expired(now_ms())
                        })
                        .await
                        .unwrap_or(0);
                        if removed > 0 {
                            debug!("relay GC evicted {removed} expired envelopes");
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
                "UniSync zero-knowledge relay listening on http://{local_addr} (persistent={persistent})"
            );
            loop {
                tokio::select! {
                    _ = stop.recv() => break,
                    accepted = listener.accept() => {
                        let Ok((stream, _peer)) = accepted else { continue; };
                        let store_c = store.clone();
                        let cfg_c = cfg.clone();
                        tokio::spawn(async move {
                            if let Err(e) = handle_http_conn(stream, store_c, cfg_c).await {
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

async fn handle_http_conn(
    mut stream: TcpStream,
    store: Arc<Mutex<MailboxStore>>,
    cfg: Arc<RelayConfig>,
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

    let mut content_length: usize = 0;
    let mut auth_header: Option<String> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if key == "content-length" {
                match val.parse::<usize>() {
                    Ok(n) => content_length = n,
                    Err(_) => {
                        write_json_resp(
                            &mut stream,
                            400,
                            "Bad Request",
                            r#"{"error":"invalid Content-Length"}"#,
                        )
                        .await?;
                        return Ok(());
                    }
                }
            } else if key == "authorization" {
                auth_header = Some(val.to_string());
            }
        }
    }

    if content_length > MAX_ENVELOPE_BODY_BYTES {
        write_json_resp(
            &mut stream,
            413,
            "Payload Too Large",
            r#"{"error":"payload too large"}"#,
        )
        .await?;
        return Ok(());
    }

    // Read remaining body bytes if any
    let body_start = header_end + 4;
    let read_body = tokio::time::timeout(HTTP_READ_TIMEOUT, async {
        while buf.len() - body_start < content_length {
            let n = stream.read(&mut chunk).await?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.len() - body_start > MAX_ENVELOPE_BODY_BYTES {
                return Ok(false);
            }
        }
        Ok::<bool, std::io::Error>(true)
    })
    .await;

    match read_body {
        Ok(Ok(true)) => {}
        Ok(Ok(false)) => {
            write_json_resp(
                &mut stream,
                413,
                "Payload Too Large",
                r#"{"error":"payload too large"}"#,
            )
            .await?;
            return Ok(());
        }
        Ok(Err(_)) | Err(_) => return Ok(()),
    }

    if buf.len() - body_start < content_length {
        write_json_resp(
            &mut stream,
            400,
            "Bad Request",
            r#"{"error":"incomplete request body"}"#,
        )
        .await?;
        return Ok(());
    }

    let body = &buf[body_start..body_start + content_length];
    let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));

    // Unauthenticated health probe (`/healthz` and `/health`)
    if method == "GET" && (path == "/healthz" || path == "/health") {
        let s = store.clone();
        let (tags, envelopes, last_seq, persistent) = tokio::task::spawn_blocking(move || {
            let guard = s.lock().expect("store");
            let (t, e, seq) = guard.stats();
            (t, e, seq, guard.is_persistent())
        })
        .await
        .unwrap_or((0, 0, 0, false));
        let json = serde_json::json!({
            "ok": true,
            "service": "unisync-relay",
            "zero_knowledge": true,
            "persistent": persistent,
            "sequenced_mailboxes": true,
            "active_routing_tags": tags,
            "stored_envelopes": envelopes,
            "last_sequence": last_seq,
        })
        .to_string();
        write_json_resp(&mut stream, 200, "OK", &json).await?;
        return Ok(());
    }

    // Optional Bearer token authentication (constant-time comparison)
    if let Some(expected_tok) = &cfg.bearer_token {
        let provided = auth_header
            .as_deref()
            .and_then(|h| h.strip_prefix("Bearer "))
            .unwrap_or("");
        let ok: bool = provided.as_bytes().ct_eq(expected_tok.as_bytes()).into();
        if !ok {
            write_json_resp(&mut stream, 401, "Unauthorized", r#"{"error":"unauthorized"}"#).await?;
            return Ok(());
        }
    }

    match (method.as_str(), path) {
        ("POST", "/v1/envelopes") => {
            let env: RelayEnvelope = match serde_json::from_slice(body) {
                Ok(e) => e,
                Err(e) => {
                    warn!("rejected malformed relay envelope: {e}");
                    write_json_resp(
                        &mut stream,
                        400,
                        "Bad Request",
                        r#"{"error":"invalid envelope JSON"}"#,
                    )
                    .await?;
                    return Ok(());
                }
            };
            let env_id = env.envelope_id.to_string();
            let s = store.clone();
            let max_per_tag = cfg.max_envelopes_per_tag;
            let max_total_tags = cfg.max_total_tags;
            let max_ttl_secs = cfg.max_ttl_secs;
            let res = tokio::task::spawn_blocking(move || {
                s.lock().expect("store").insert(
                    env,
                    now_ms(),
                    max_per_tag,
                    max_total_tags,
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
                    write_json_resp(&mut stream, 202, "Accepted", &resp).await?;
                }
                Err(InsertError::BadRequest(reason)) => {
                    let resp = serde_json::json!({ "error": reason }).to_string();
                    write_json_resp(&mut stream, 400, "Bad Request", &resp).await?;
                }
                Err(InsertError::Capacity(reason)) => {
                    let resp = serde_json::json!({ "error": reason }).to_string();
                    write_json_resp(&mut stream, 429, "Too Many Requests", &resp).await?;
                }
                Err(InsertError::Storage(reason)) => {
                    warn!("relay storage error: {reason}");
                    let resp = serde_json::json!({ "error": "storage error" }).to_string();
                    write_json_resp(&mut stream, 500, "Internal Server Error", &resp).await?;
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
                    )
                    .await?;
                    return Ok(());
                }
                Ok(Some(n)) => usize::try_from(n).unwrap_or(default_limit).min(default_limit),
                Ok(None) => default_limit,
            };

            let s = store.clone();
            let entries = tokio::task::spawn_blocking(move || {
                s.lock()
                    .expect("store")
                    .query_mailbox(&tag, after_seq, limit, now_ms())
            })
            .await
            .unwrap_or_default();
            let json = serde_json::to_string(&entries).unwrap_or_else(|_| "[]".into());
            write_json_resp(&mut stream, 200, "OK", &json).await?;
        }
        ("GET", p) if p.starts_with("/v1/envelopes/") => {
            let tag_hex = &p["/v1/envelopes/".len()..];
            let Some(tag) = parse_routing_tag_hex(tag_hex) else {
                write_json_resp(
                    &mut stream,
                    400,
                    "Bad Request",
                    r#"{"error":"invalid routing tag hex"}"#,
                )
                .await?;
                return Ok(());
            };

            let since_ms = parse_query_u64(query, "since_ms").unwrap_or(0);
            let s = store.clone();
            let list = tokio::task::spawn_blocking(move || {
                s.lock()
                    .expect("store")
                    .query_legacy(&tag, since_ms, now_ms())
            })
            .await
            .unwrap_or_default();
            let json = serde_json::to_string(&list).unwrap_or_else(|_| "[]".into());
            write_json_resp(&mut stream, 200, "OK", &json).await?;
        }
        _ => {
            write_json_resp(&mut stream, 404, "Not Found", r#"{"error":"not found"}"#).await?;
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

async fn write_json_resp(
    stream: &mut TcpStream,
    code: u16,
    reason: &str,
    body: &str,
) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.flush().await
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

        // Start instance #1 with persistent storage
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

        // Verify persisted file exists and contains no plaintext
        let live_file = envelope_file_path(&storage_dir, &tag, env_live.envelope_id);
        assert!(live_file.exists(), "envelope must be persisted on disk before 202");
        let raw_disk = fs::read_to_string(&live_file).unwrap();
        assert!(!raw_disk.contains("Survives relay restart cleanly!"));

        relay1.shutdown();

        // Simulate existing data compatibility + crash artifacts in storage_dir before restart:
        // 1) A legacy raw `RelayEnvelope` file (without v1 wrapper)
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

        // 2) An expired persisted envelope that should be evicted on startup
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

        // 3) An orphaned .tmp file and a corrupt .json file
        let tag_dir = tag_dir_path(&storage_dir, &tag);
        let orphan_tmp = tag_dir.join(".interrupted-write.tmp");
        let corrupt_json = tag_dir.join("corrupt-entry.json");
        fs::write(&orphan_tmp, b"{partial").unwrap();
        fs::write(&corrupt_json, b"not-valid-json").unwrap();

        // Start instance #2 pointing at the SAME storage_dir
        let relay2 = spawn_relay_server(RelayConfig {
            bind_addr: ([127, 0, 0, 1], 0).into(),
            bearer_token: Some(token.clone()),
            storage_dir: Some(storage_dir.clone()),
            ..Default::default()
        })
        .await
        .expect("spawn relay2");

        // Expired file and orphan tmp file must be cleaned up on boot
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

        // Verify /healthz reports persistent=true and 2 stored envelopes
        let health: serde_json::Value = reqwest::get(format!("http://{}/healthz", relay2.local_addr))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(health["ok"], true);
        assert_eq!(health["persistent"], true);
        assert_eq!(health["stored_envelopes"], 2);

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

        // Verify before restart
        let client1 = RelayClient::new(base_url, None);
        let before = client1
            .poll_messages(circle_id, epoch, &epoch_key, 0)
            .await
            .unwrap();
        let before_ids: HashSet<Uuid> = before.iter().map(|(e, _)| e.envelope_id).collect();
        assert_eq!(before_ids, expected_ids);

        relay1.shutdown();

        // Verify ALL 32 survive restart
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

        // 1. ttl_secs == 0 rejected with 400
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

        // 2. Already-expired envelope rejected with 400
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

        // 3. Upload 5 chronological envelopes -> only newest 3 kept on disk and in memory
        let base_ts = now_ms();
        let mut envs = Vec::new();
        for i in 0..5u64 {
            let env = seal_relay_envelope(
                circle_id,
                epoch,
                &epoch_key,
                &WireMessage::PushPaste(sample_record(&format!("msg-{i}"))),
                base_ts + i * 10,
                999_999, // exceeds max_ttl_secs -> clamped to 120s
            )
            .unwrap();
            let resp = http.post(&post_url).json(&env).send().await.unwrap();
            assert_eq!(resp.status().as_u16(), 202);
            envs.push(env);
        }

        // Duplicate POST of an existing envelope is idempotent (202, no duplicate, same sequence)
        let dup_resp = http.post(&post_url).json(&envs[4]).send().await.unwrap();
        assert_eq!(dup_resp.status().as_u16(), 202);
        let dup_body: serde_json::Value = dup_resp.json().await.unwrap();
        assert_eq!(dup_body["sequence"], 5);

        // Second tag exceeds max_total_tags = 1 -> 429 Too Many Requests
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

        // Verify disk files match the 3 surviving envelopes (msg-2, msg-3, msg-4)
        assert!(!envelope_file_path(&storage_dir, &tag, envs[0].envelope_id).exists());
        assert!(!envelope_file_path(&storage_dir, &tag, envs[1].envelope_id).exists());
        assert!(envelope_file_path(&storage_dir, &tag, envs[2].envelope_id).exists());
        assert!(envelope_file_path(&storage_dir, &tag, envs[3].envelope_id).exists());
        assert!(envelope_file_path(&storage_dir, &tag, envs[4].envelope_id).exists());

        relay1.shutdown();

        // Restart and verify exact 3 surviving envelopes + clamped ttl_secs == 120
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

        // `since_ms` filtering works accurately after restart
        let filtered = client2
            .poll_messages(circle_id, epoch, &epoch_key, base_ts + 30)
            .await
            .unwrap();
        assert_eq!(filtered.len(), 2);

        // Offline-aged upload with an older created_at_ms gets a strictly newer sequence
        // and is accepted (evicting oldest sequence msg-2) rather than dropped.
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

        // Future-skewed created_at_ms cannot bypass max_ttl_secs on disk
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
        let saved_raw = fs::read(envelope_file_path(&storage_dir, &tag, future_env.envelope_id)).unwrap();
        let saved_v1: PersistedEnvelopeV1 = serde_json::from_slice(&saved_raw).unwrap();
        assert_eq!(saved_v1.sequence, Some(7));
        assert!(
            saved_v1.expires_at_ms <= now_ms() + 125_000,
            "server-clamped expires_at_ms must not exceed now + max_ttl_secs"
        );

        relay2.shutdown();
    }

    #[tokio::test]
    async fn sequenced_mailbox_endpoint_paginates_enforces_auth_and_survives_restart_and_empty_expiry() {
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

        // 1. Auth required on GET /v1/mailboxes/{tag}
        let unauth = http
            .get(format!("{base1}/v1/mailboxes/{tag_hex}?after_seq=0&limit=8"))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status().as_u16(), 401);

        // 2. Malformed query params / tag rejected with 400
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

        // 3. Upload 12 envelopes (including one with an older created_at_ms)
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

        // Duplicate POST preserves exact sequence without advancing high-water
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

        // 4. Paginate via GET /v1/mailboxes/{tag}?after_seq=<u64>&limit=8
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
        assert_eq!(
            page2.iter().map(|e| e.envelope.envelope_id).collect::<Vec<_>>(),
            uploaded[8..12].iter().map(|e| e.envelope_id).collect::<Vec<_>>()
        );

        let caught_up: Vec<MailboxEntry> = http
            .get(format!("{base1}/v1/mailboxes/{tag_hex}?after_seq=12&limit=8"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(caught_up.is_empty());

        // Legacy /v1/envelopes/{tag}?since_ms still works in parallel
        let client1 = RelayClient::new(&base1, Some(token.clone()));
        let legacy_polled = client1
            .poll_messages(circle_id, epoch, &epoch_key, 0)
            .await
            .unwrap();
        assert_eq!(legacy_polled.len(), 12);

        relay1.shutdown();

        // 5. Simulate ALL envelopes expiring while offline (empty queue on disk!),
        //    leaving only state.json, then restart and confirm sequence strictly > 12!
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

        // Queue is completely empty after expired boot GC
        let after_empty: Vec<MailboxEntry> = http
            .get(format!("{base2}/v1/mailboxes/{tag_hex}?after_seq=0&limit=8"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(after_empty.is_empty());

        // New upload after restart + empty queue MUST get sequence 13 (> previous checkpoint 12)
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

        // Client resuming from its old checkpoint `after_seq=12` receives sequence 13!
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
        assert_eq!(resumed[0].envelope.envelope_id, after_restart_env.envelope_id);

        relay2.shutdown();
    }
}
