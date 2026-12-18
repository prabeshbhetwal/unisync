//! Storage, retention policy, cleanup, transfer-history, and pairing-lockout controls
//! for the UniSync mobile workspace dispatcher (`controls.<action>`).
//!
//! This module is intentionally self-contained (zero imports from private `crate::*` items)
//! so integration tests can verify it directly against live `UniSyncEngine` instances and
//! the FFI crate root can wire `mod workspace;` cleanly.
//!
//! Persistence hooks for `crates/unisync-ffi/src/lib.rs`:
//! - Call [`apply_persisted_config`] before [`UniSyncEngine::start`].
//! - Call [`register_engine`] after [`UniSyncEngine::start`].
//! - Call [`unregister_engine`] inside `stop_engine()` before dropping `engine`.
//! - Optionally call [`update_download_dir`] when `configure_transfers` changes the save folder.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use unisync_core::{
    now_unix_ms, EngineConfig, SearchFilter, TransferStatus, UniSyncEngine, MAX_PAIRING_FAILURES,
    UNDO_GRACE_MS,
};
use uuid::Uuid;

const CONTROLS_FILE_NAME: &str = "storage_controls.json";
const CONTROLS_SCHEMA_VERSION: u32 = 1;

const MIN_MEDIA_TTL_DAYS: u32 = 1;
const MAX_MEDIA_TTL_DAYS: u32 = 365;
const DEFAULT_MEDIA_TTL_DAYS: u32 = 7;

const MIN_STORAGE_MB: u32 = 128;
const MAX_STORAGE_MB: u32 = 102_400;
const DEFAULT_STORAGE_MB: u32 = 2048;

const MS_PER_DAY: u64 = 86_400_000;
const BYTES_PER_MB: u64 = 1_048_576;
const CLEAR_UNPINNED_PAGE_SIZE: u32 = 250;
const UNDO_WINDOW_SECONDS: u64 = UNDO_GRACE_MS / 1000;

/// Versioned retention & storage policy persisted to `<data_dir>/storage_controls.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[allow(dead_code)]
pub(crate) struct PersistedControls {
    pub(crate) version: u32,
    pub(crate) media_ttl_days: u32,
    pub(crate) max_storage_mb: u32,
    pub(crate) updated_at_ms: u64,
}

impl Default for PersistedControls {
    fn default() -> Self {
        Self {
            version: CONTROLS_SCHEMA_VERSION,
            media_ttl_days: DEFAULT_MEDIA_TTL_DAYS,
            max_storage_mb: DEFAULT_STORAGE_MB,
            updated_at_ms: 0,
        }
    }
}

impl PersistedControls {
    fn media_ttl_ms(self) -> u64 {
        u64::from(self.media_ttl_days).saturating_mul(MS_PER_DAY)
    }

    fn max_storage_bytes(self) -> u64 {
        u64::from(self.max_storage_mb).saturating_mul(BYTES_PER_MB)
    }
}

#[derive(Debug, Clone)]
struct EngineContext {
    data_dir: Option<PathBuf>,
    download_dir: Option<PathBuf>,
    policy: PersistedControls,
}

#[derive(Debug, Clone)]
struct FallbackContext {
    data_dir: PathBuf,
    download_dir: PathBuf,
    policy: PersistedControls,
}

#[derive(Default)]
struct ControlsRegistry {
    engines: HashMap<usize, EngineContext>,
    fallback: Option<FallbackContext>,
}

static REGISTRY: OnceLock<Mutex<ControlsRegistry>> = OnceLock::new();

fn lock_registry() -> MutexGuard<'static, ControlsRegistry> {
    REGISTRY
        .get_or_init(|| Mutex::new(ControlsRegistry::default()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn engine_key(engine: &Arc<UniSyncEngine>) -> usize {
    Arc::as_ptr(engine) as usize
}

fn default_download_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("received-files")
}

fn parse_clamped_u32(val: Option<&Value>, min: u32, max: u32, default: u32) -> u32 {
    let Some(v) = val else {
        return default;
    };
    if let Some(n) = v.as_i64() {
        return n.clamp(i64::from(min), i64::from(max)) as u32;
    }
    if let Some(n) = v.as_u64() {
        return n.clamp(u64::from(min), u64::from(max)) as u32;
    }
    if let Some(n) = v.as_f64() {
        if n.is_finite() {
            return n.round().clamp(f64::from(min), f64::from(max)) as u32;
        }
    }
    default
}

fn load_persisted_controls(data_dir: &Path) -> PersistedControls {
    let path = data_dir.join(CONTROLS_FILE_NAME);
    let raw = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return PersistedControls::default();
        }
        Err(err) => {
            tracing::warn!(
                "failed to read {} (falling back to defaults): {err}",
                path.display()
            );
            return PersistedControls::default();
        }
    };

    let parsed: Value = match serde_json::from_slice(&raw) {
        Ok(val) => val,
        Err(err) => {
            tracing::warn!(
                "corrupted JSON in {} (falling back to defaults): {err}",
                path.display()
            );
            return PersistedControls::default();
        }
    };

    let Some(obj) = parsed.as_object() else {
        tracing::warn!(
            "non-object JSON in {} (falling back to defaults)",
            path.display()
        );
        return PersistedControls::default();
    };

    PersistedControls {
        version: CONTROLS_SCHEMA_VERSION,
        media_ttl_days: parse_clamped_u32(
            obj.get("media_ttl_days"),
            MIN_MEDIA_TTL_DAYS,
            MAX_MEDIA_TTL_DAYS,
            DEFAULT_MEDIA_TTL_DAYS,
        ),
        max_storage_mb: parse_clamped_u32(
            obj.get("max_storage_mb"),
            MIN_STORAGE_MB,
            MAX_STORAGE_MB,
            DEFAULT_STORAGE_MB,
        ),
        updated_at_ms: obj
            .get("updated_at_ms")
            .and_then(Value::as_u64)
            .unwrap_or(0),
    }
}

fn save_persisted_controls(data_dir: &Path, policy: &PersistedControls) -> Result<(), String> {
    std::fs::create_dir_all(data_dir)
        .map_err(|e| format!("Failed to prepare controls directory: {e}"))?;

    let payload = serde_json::to_vec_pretty(policy)
        .map_err(|e| format!("Failed to serialize storage policy: {e}"))?;

    let target = data_dir.join(CONTROLS_FILE_NAME);
    let tmp = data_dir.join(format!(".{CONTROLS_FILE_NAME}.{}.tmp", Uuid::new_v4()));

    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let write_res = (|| -> std::io::Result<()> {
        let mut file = opts.open(&tmp)?;
        file.write_all(&payload)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Failed to write storage policy file: {err}"));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(err) = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!(
                "Failed to secure storage policy permissions: {err}"
            ));
        }
    }

    if let Err(err) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Failed to commit storage policy file: {err}"));
    }

    Ok(())
}

/// Loads persisted retention & storage settings from `<cfg.data_dir>/storage_controls.json`,
/// clamping any corrupted values into desktop bounds, applies them to `cfg`, and records
/// fallback `(data_dir, download_dir)` paths before [`UniSyncEngine::start`].
pub(crate) fn apply_persisted_config(cfg: &mut EngineConfig) -> PersistedControls {
    let policy = load_persisted_controls(&cfg.data_dir);
    cfg.media_ttl_ms = policy.media_ttl_ms();
    cfg.max_storage_bytes = policy.max_storage_bytes();

    let mut reg = lock_registry();
    reg.fallback = Some(FallbackContext {
        data_dir: cfg.data_dir.clone(),
        download_dir: cfg.download_dir.clone(),
        policy,
    });
    policy
}

/// Registers an active `UniSyncEngine` instance with its `data_dir` and optional custom
/// `download_dir`, loads persisted settings from disk, and applies them to the live engine
/// so standalone calls work even without [`apply_persisted_config`].
pub(crate) fn register_engine(
    engine: &Arc<UniSyncEngine>,
    data_dir: PathBuf,
    download_dir: Option<PathBuf>,
) {
    let policy = load_persisted_controls(&data_dir);
    engine.set_retention_policy(policy.media_ttl_ms(), policy.max_storage_bytes());

    let mut reg = lock_registry();
    let resolved_download_dir = download_dir.unwrap_or_else(|| {
        reg.fallback
            .as_ref()
            .filter(|fb| fb.data_dir == data_dir)
            .map(|fb| fb.download_dir.clone())
            .unwrap_or_else(|| default_download_dir(&data_dir))
    });

    if let Some(fb) = reg.fallback.as_mut() {
        if fb.data_dir == data_dir {
            fb.download_dir = resolved_download_dir.clone();
            fb.policy = policy;
        }
    }

    reg.engines.insert(
        engine_key(engine),
        EngineContext {
            data_dir: Some(data_dir),
            download_dir: Some(resolved_download_dir),
            policy,
        },
    );
}

/// Removes the per-engine registry entry and clears any matching fallback paths.
/// Call from `stop_engine()` before dropping `engine`.
pub(crate) fn unregister_engine(engine: &Arc<UniSyncEngine>) {
    let mut reg = lock_registry();
    let removed = reg.engines.remove(&engine_key(engine));
    if let Some(entry) = removed {
        if let Some(ref removed_dir) = entry.data_dir {
            if reg
                .fallback
                .as_ref()
                .is_some_and(|fb| &fb.data_dir == removed_dir)
            {
                reg.fallback = None;
            }
        }
    } else if reg.engines.is_empty() {
        reg.fallback = None;
    }
}

/// Updates the tracked transfer download directory for disk usage metrics.
/// Optional hook for `configure_transfers`.
#[allow(dead_code)]
pub(crate) fn update_download_dir(engine: &Arc<UniSyncEngine>, download_dir: PathBuf) {
    let mut guard = lock_registry();
    let reg = &mut *guard;
    let key = engine_key(engine);
    if let Some(entry) = reg.engines.get_mut(&key) {
        entry.download_dir = Some(download_dir.clone());
        if let Some(ref entry_data_dir) = entry.data_dir {
            if let Some(fb) = reg.fallback.as_mut() {
                if &fb.data_dir == entry_data_dir {
                    fb.download_dir = download_dir;
                }
            }
        }
    } else if reg.engines.is_empty() {
        if let Some(fb) = reg.fallback.as_mut() {
            fb.download_dir = download_dir;
        }
    }
}

fn resolve_engine_context(engine: &Arc<UniSyncEngine>) -> EngineContext {
    let reg = lock_registry();
    if let Some(entry) = reg.engines.get(&engine_key(engine)) {
        return entry.clone();
    }
    if let Some(ref fb) = reg.fallback {
        let claimed = reg
            .engines
            .values()
            .any(|entry| entry.data_dir.as_ref() == Some(&fb.data_dir));
        if !claimed {
            return EngineContext {
                data_dir: Some(fb.data_dir.clone()),
                download_dir: Some(fb.download_dir.clone()),
                policy: fb.policy,
            };
        }
    }
    EngineContext {
        data_dir: None,
        download_dir: None,
        policy: PersistedControls::default(),
    }
}

fn store_updated_policy(
    engine: &Arc<UniSyncEngine>,
    ctx: &EngineContext,
    policy: PersistedControls,
) {
    let mut reg = lock_registry();
    let key = engine_key(engine);
    if let Some(entry) = reg.engines.get_mut(&key) {
        entry.policy = policy;
    } else {
        reg.engines.insert(
            key,
            EngineContext {
                data_dir: ctx.data_dir.clone(),
                download_dir: ctx.download_dir.clone(),
                policy,
            },
        );
    }
    if let Some(ref data_dir) = ctx.data_dir {
        if let Some(fb) = reg.fallback.as_mut() {
            if &fb.data_dir == data_dir {
                fb.policy = policy;
            }
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct DiskMetrics {
    total_bytes: u64,
    database_bytes: u64,
    blobs_bytes: u64,
    blob_file_count: u64,
    clipboard_cache_bytes: u64,
    received_transfers_bytes: u64,
}

fn normalize_path_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn canonicalize_best_effort(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    let normalized = normalize_path_lexical(path);
    let mut prefix = normalized.as_path();
    let mut suffix_parts = Vec::new();
    while !prefix.exists() {
        let Some(name) = prefix.file_name() else {
            return normalized;
        };
        suffix_parts.push(name.to_os_string());
        let Some(parent) = prefix.parent() else {
            return normalized;
        };
        prefix = parent;
    }
    let mut base = std::fs::canonicalize(prefix).unwrap_or_else(|_| prefix.to_path_buf());
    for part in suffix_parts.into_iter().rev() {
        base.push(part);
    }
    base
}

fn is_same_or_descendant(candidate: &Path, ancestor: &Path) -> bool {
    let cand = canonicalize_best_effort(candidate);
    let anc = canonicalize_best_effort(ancestor);
    cand.starts_with(&anc)
}

fn file_size_no_symlink(path: &Path) -> u64 {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_symlink() && meta.file_type().is_file() => meta.len(),
        _ => 0,
    }
}

fn walk_dir_no_symlinks(root: &Path, exclude_dir: Option<&Path>) -> (u64, u64) {
    let meta = match std::fs::symlink_metadata(root) {
        Ok(m) => m,
        Err(_) => return (0, 0),
    };
    if meta.file_type().is_symlink() {
        return (0, 0);
    }
    if meta.file_type().is_file() {
        return (meta.len(), 1);
    }
    if !meta.file_type().is_dir() {
        return (0, 0);
    }

    let excluded_canon = exclude_dir.map(canonicalize_best_effort);
    if let Some(ref excluded) = excluded_canon {
        if canonicalize_best_effort(root) == *excluded {
            return (0, 0);
        }
    }

    let mut total_bytes = 0u64;
    let mut file_count = 0u64;
    let mut stack = vec![root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let entry_meta = match std::fs::symlink_metadata(&path) {
                Ok(m) => m,
                Err(_) => continue,
            };
            if entry_meta.file_type().is_symlink() {
                continue;
            }
            if entry_meta.file_type().is_dir() {
                if let Some(ref excluded) = excluded_canon {
                    if canonicalize_best_effort(&path) == *excluded {
                        continue;
                    }
                }
                stack.push(path);
            } else if entry_meta.file_type().is_file() {
                total_bytes = total_bytes.saturating_add(entry_meta.len());
                file_count = file_count.saturating_add(1);
            }
        }
    }

    (total_bytes, file_count)
}

fn scan_disk_usage(data_dir: &Path, download_dir: &Path) -> DiskMetrics {
    let database_bytes = file_size_no_symlink(&data_dir.join("unisync.db"))
        .saturating_add(file_size_no_symlink(&data_dir.join("unisync.db-wal")))
        .saturating_add(file_size_no_symlink(&data_dir.join("unisync.db-shm")));

    let (blobs_bytes, blob_file_count) = walk_dir_no_symlinks(&data_dir.join("blobs"), None);
    let (clipboard_cache_bytes, _) =
        walk_dir_no_symlinks(&data_dir.join("clipboard-downloads"), None);
    let (received_transfers_bytes, _) = walk_dir_no_symlinks(download_dir, None);

    let (data_dir_bytes, _) = walk_dir_no_symlinks(data_dir, None);
    let total_bytes = if is_same_or_descendant(download_dir, data_dir) {
        data_dir_bytes
    } else {
        let (outside_download_bytes, _) = walk_dir_no_symlinks(download_dir, Some(data_dir));
        data_dir_bytes.saturating_add(outside_download_bytes)
    };

    DiskMetrics {
        total_bytes,
        database_bytes,
        blobs_bytes,
        blob_file_count,
        clipboard_cache_bytes,
        received_transfers_bytes,
    }
}

fn measure_total_bytes(ctx: &EngineContext) -> u64 {
    let Some(ref data_dir) = ctx.data_dir else {
        return 0;
    };
    let download_dir = ctx
        .download_dir
        .clone()
        .unwrap_or_else(|| default_download_dir(data_dir));
    scan_disk_usage(data_dir, &download_dir).total_bytes
}

#[derive(Debug, Default, Clone, Copy)]
struct TransferCounts {
    active_count: u64,
    finished_count: u64,
    completed_count: u64,
    declined_count: u64,
    cancelled_count: u64,
    failed_count: u64,
    total_count: u64,
}

fn count_transfers(engine: &UniSyncEngine) -> TransferCounts {
    let transfers = engine.list_transfers();
    let mut counts = TransferCounts {
        total_count: transfers.len() as u64,
        ..TransferCounts::default()
    };
    for t in transfers {
        match t.status {
            TransferStatus::Offered | TransferStatus::Transferring => {
                counts.active_count = counts.active_count.saturating_add(1);
            }
            TransferStatus::Completed => {
                counts.completed_count = counts.completed_count.saturating_add(1);
                counts.finished_count = counts.finished_count.saturating_add(1);
            }
            TransferStatus::Declined => {
                counts.declined_count = counts.declined_count.saturating_add(1);
                counts.finished_count = counts.finished_count.saturating_add(1);
            }
            TransferStatus::Cancelled => {
                counts.cancelled_count = counts.cancelled_count.saturating_add(1);
                counts.finished_count = counts.finished_count.saturating_add(1);
            }
            TransferStatus::Failed => {
                counts.failed_count = counts.failed_count.saturating_add(1);
                counts.finished_count = counts.finished_count.saturating_add(1);
            }
        }
    }
    counts
}

fn policy_json(policy: PersistedControls, persisted: bool) -> Value {
    json!({
        "media_ttl_days": policy.media_ttl_days,
        "max_storage_mb": policy.max_storage_mb,
        "min_media_ttl_days": MIN_MEDIA_TTL_DAYS,
        "max_media_ttl_days": MAX_MEDIA_TTL_DAYS,
        "min_storage_mb": MIN_STORAGE_MB,
        "max_storage_mb_limit": MAX_STORAGE_MB,
        "default_media_ttl_days": DEFAULT_MEDIA_TTL_DAYS,
        "default_storage_mb": DEFAULT_STORAGE_MB,
        "persisted": persisted,
        "updated_at_ms": policy.updated_at_ms,
    })
}

async fn build_status(engine: Arc<UniSyncEngine>) -> Result<Value, String> {
    let ctx = resolve_engine_context(&engine);
    let data_dir_known = ctx.data_dir.is_some();
    let persisted = data_dir_known;
    let policy = ctx.policy;

    let (disk, summary, transfers) = tokio::task::spawn_blocking(move || {
        let disk = match ctx.data_dir {
            Some(ref data_dir) => {
                let download_dir = ctx
                    .download_dir
                    .clone()
                    .unwrap_or_else(|| default_download_dir(data_dir));
                scan_disk_usage(data_dir, &download_dir)
            }
            None => DiskMetrics::default(),
        };
        let summary = engine
            .storage()
            .count_summary()
            .map_err(|e| format!("Failed to read storage counts: {e}"))?;
        let transfers = count_transfers(&engine);
        Ok::<_, String>((disk, summary, transfers))
    })
    .await
    .map_err(|e| format!("Storage status task interrupted: {e}"))??;

    let max_storage_bytes = policy.max_storage_bytes();
    let usage_percent = if max_storage_bytes == 0 {
        0.0
    } else {
        ((disk.total_bytes as f64 / max_storage_bytes as f64) * 100.0).clamp(0.0, 999.9)
    };
    let total_items = summary.total as u64;
    let pinned_items = summary.pinned as u64;
    let unpinned_items = total_items.saturating_sub(pinned_items);
    let active_otps = summary.active_otps as u64;

    Ok(json!({
        "policy": policy_json(policy, persisted),
        "storage": {
            "data_dir_known": data_dir_known,
            "total_bytes": disk.total_bytes,
            "database_bytes": disk.database_bytes,
            "blobs_bytes": disk.blobs_bytes,
            "blob_file_count": disk.blob_file_count,
            "clipboard_cache_bytes": disk.clipboard_cache_bytes,
            "received_transfers_bytes": disk.received_transfers_bytes,
            "max_storage_bytes": max_storage_bytes,
            "usage_percent": usage_percent,
            "total_items": total_items,
            "pinned_items": pinned_items,
            "unpinned_items": unpinned_items,
            "active_otps": active_otps,
        },
        "transfers": {
            "active_count": transfers.active_count,
            "finished_count": transfers.finished_count,
            "completed_count": transfers.completed_count,
            "declined_count": transfers.declined_count,
            "cancelled_count": transfers.cancelled_count,
            "failed_count": transfers.failed_count,
            "total_count": transfers.total_count,
        },
        "pairing_lockout": {
            "reset_supported": true,
            "status_readable": false,
            "max_failed_attempts": MAX_PAIRING_FAILURES,
        },
    }))
}

fn require_confirm(args: &Value, error_msg: &'static str) -> Result<(), String> {
    if args.get("confirm").and_then(Value::as_bool) == Some(true) {
        Ok(())
    } else {
        Err(error_msg.to_string())
    }
}

fn require_bounded_int(args: &Value, field: &str, min: u32, max: u32) -> Result<u32, String> {
    let Some(obj) = args.as_object() else {
        return Err(format!("Missing required integer field '{field}'."));
    };
    let Some(val) = obj.get(field) else {
        return Err(format!("Missing required integer field '{field}'."));
    };
    let Value::Number(num) = val else {
        return Err(format!(
            "'{field}' must be an integer between {min} and {max}."
        ));
    };
    if let Some(i) = num.as_i64() {
        if i < i64::from(min) || i > i64::from(max) {
            return Err(format!("'{field}' must be between {min} and {max}."));
        }
        return Ok(i as u32);
    }
    if let Some(u) = num.as_u64() {
        if u < u64::from(min) || u > u64::from(max) {
            return Err(format!("'{field}' must be between {min} and {max}."));
        }
        return Ok(u as u32);
    }
    Err(format!(
        "'{field}' must be an integer between {min} and {max}."
    ))
}

async fn handle_set_policy(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let media_ttl_days = require_bounded_int(
        &args,
        "media_ttl_days",
        MIN_MEDIA_TTL_DAYS,
        MAX_MEDIA_TTL_DAYS,
    )?;
    let max_storage_mb =
        require_bounded_int(&args, "max_storage_mb", MIN_STORAGE_MB, MAX_STORAGE_MB)?;

    let ctx = resolve_engine_context(&engine);
    let policy = PersistedControls {
        version: CONTROLS_SCHEMA_VERSION,
        media_ttl_days,
        max_storage_mb,
        updated_at_ms: now_unix_ms(),
    };

    let persisted = if let Some(data_dir) = ctx.data_dir.clone() {
        tokio::task::spawn_blocking(move || save_persisted_controls(&data_dir, &policy))
            .await
            .map_err(|e| format!("Policy persistence task interrupted: {e}"))??;
        true
    } else {
        false
    };

    engine.set_retention_policy(policy.media_ttl_ms(), policy.max_storage_bytes());
    store_updated_policy(&engine, &ctx, policy);

    let status = build_status(engine).await?;
    Ok(json!({
        "saved": true,
        "persisted": persisted,
        "policy": status["policy"].clone(),
        "status": status,
    }))
}

async fn handle_run_gc(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    require_confirm(
        &args,
        "Explicit confirmation is required to run storage cleanup.",
    )?;

    let ctx = resolve_engine_context(&engine);
    let eng_for_gc = Arc::clone(&engine);

    let (before_bytes, expired_items_purged, removed_blobs, wal_checkpointed) =
        tokio::task::spawn_blocking(move || {
            let before_bytes = measure_total_bytes(&ctx);
            let expired = eng_for_gc
                .purge_expired_items()
                .map_err(|e| format!("Failed to purge expired items: {e}"))?;
            let removed_blobs = eng_for_gc
                .run_gc()
                .map_err(|e| format!("Failed to run storage cleanup: {e}"))?;
            let wal_checkpointed = match eng_for_gc.checkpoint_wal() {
                Ok(()) => true,
                Err(err) => {
                    tracing::warn!("WAL checkpoint failed during controls.run_gc: {err}");
                    false
                }
            };
            Ok::<_, String>((
                before_bytes,
                expired.len() as u64,
                removed_blobs as u64,
                wal_checkpointed,
            ))
        })
        .await
        .map_err(|e| format!("Storage cleanup task interrupted: {e}"))??;

    let status = build_status(engine).await?;
    let after_bytes = status["storage"]["total_bytes"].as_u64().unwrap_or(0);
    let reclaimed_bytes = before_bytes.saturating_sub(after_bytes);

    Ok(json!({
        "removed_blobs": removed_blobs,
        "expired_items_purged": expired_items_purged,
        "wal_checkpointed": wal_checkpointed,
        "before_bytes": before_bytes,
        "after_bytes": after_bytes,
        "reclaimed_bytes": reclaimed_bytes,
        "status": status,
    }))
}

async fn handle_clear_finished_transfers(
    engine: Arc<UniSyncEngine>,
    args: Value,
) -> Result<Value, String> {
    require_confirm(
        &args,
        "Explicit confirmation is required to clear finished transfers.",
    )?;

    let before_finished = count_transfers(&engine).finished_count;
    engine.clear_finished_transfers();

    let status = build_status(engine).await?;
    let after_finished = status["transfers"]["finished_count"].as_u64().unwrap_or(0);
    let remaining_active_count = status["transfers"]["active_count"].as_u64().unwrap_or(0);
    let cleared_count = before_finished.saturating_sub(after_finished);

    Ok(json!({
        "cleared_count": cleared_count,
        "remaining_active_count": remaining_active_count,
        "status": status,
    }))
}

async fn handle_clear_unpinned(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    require_confirm(
        &args,
        "Explicit confirmation is required to clear unpinned clipboard history.",
    )?;

    let local_only = match args.get("local_only") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("'local_only' must be a boolean.".to_string()),
    };

    // Collect every unpinned item ID across all pages BEFORE deleting so SQLite
    // pagination offsets never shift out from under the scan.
    let eng_for_scan = Arc::clone(&engine);
    let (unpinned_ids, preserved_pinned_count) = tokio::task::spawn_blocking(move || {
        let mut offset = 0u32;
        let mut seen = HashSet::new();
        let mut unpinned_ids = Vec::new();
        let mut preserved_pinned_count = 0u64;

        loop {
            let page = eng_for_scan
                .storage()
                .search_items(&SearchFilter {
                    limit: CLEAR_UNPINNED_PAGE_SIZE,
                    offset,
                    ..SearchFilter::default()
                })
                .map_err(|e| format!("Failed to scan clipboard history: {e}"))?;

            if page.is_empty() {
                break;
            }

            let page_len = page.len() as u32;
            for rec in page {
                if !seen.insert(rec.id) {
                    continue;
                }
                if rec.is_pinned {
                    preserved_pinned_count = preserved_pinned_count.saturating_add(1);
                } else {
                    unpinned_ids.push(rec.id);
                }
            }

            if page_len < CLEAR_UNPINNED_PAGE_SIZE {
                break;
            }
            match offset.checked_add(CLEAR_UNPINNED_PAGE_SIZE) {
                Some(next) => offset = next,
                None => break,
            }
        }

        Ok::<_, String>((unpinned_ids, preserved_pinned_count))
    })
    .await
    .map_err(|e| format!("Clipboard scan task interrupted: {e}"))??;

    let mut deleted_ids = Vec::with_capacity(unpinned_ids.len());
    for id in unpinned_ids {
        let deleted = engine
            .delete_item(id, local_only)
            .await
            .map_err(|e| format!("Failed to delete clipboard item {id}: {e}"))?;
        if deleted {
            deleted_ids.push(id.to_string());
        }
    }

    let cleared_count = deleted_ids.len() as u64;
    let status = build_status(engine).await?;

    Ok(json!({
        "cleared_count": cleared_count,
        "preserved_pinned_count": preserved_pinned_count,
        "deleted_ids": deleted_ids,
        "local_only": local_only,
        "undo_window_seconds": UNDO_WINDOW_SECONDS,
        "status": status,
    }))
}

async fn handle_restore_items(engine: Arc<UniSyncEngine>, args: Value) -> Result<Value, String> {
    let Some(raw_ids) = args.get("item_ids").and_then(Value::as_array) else {
        return Err("Missing required array field 'item_ids'.".to_string());
    };

    let mut parsed_ids = Vec::with_capacity(raw_ids.len());
    for raw in raw_ids {
        let Some(id_str) = raw.as_str() else {
            return Err("Each entry in 'item_ids' must be a UUID string.".to_string());
        };
        let uuid = Uuid::parse_str(id_str).map_err(|_| format!("Invalid item UUID: {id_str}"))?;
        parsed_ids.push(uuid);
    }

    let mut restored_count = 0u64;
    let mut not_restored_count = 0u64;
    for id in parsed_ids {
        let restored = engine
            .restore_item(id)
            .await
            .map_err(|e| format!("Failed to restore clipboard item {id}: {e}"))?;
        if restored {
            restored_count = restored_count.saturating_add(1);
        } else {
            not_restored_count = not_restored_count.saturating_add(1);
        }
    }

    let status = build_status(engine).await?;
    Ok(json!({
        "restored_count": restored_count,
        "not_restored_count": not_restored_count,
        "status": status,
    }))
}

async fn handle_reset_pairing_lockout(
    engine: Arc<UniSyncEngine>,
    args: Value,
) -> Result<Value, String> {
    require_confirm(
        &args,
        "Explicit confirmation is required to reset the pairing lockout.",
    )?;

    engine.reset_pairing_lockout();
    let status = build_status(engine).await?;

    Ok(json!({
        "reset": true,
        "status": status,
    }))
}

/// Dispatches `controls.<op>` workspace operations (receiving the `<op>` suffix).
/// Always returns a JSON object (`serde_json::Value::Object`) on success.
pub(crate) async fn handle(
    engine: Arc<UniSyncEngine>,
    op: &str,
    args: Value,
) -> Result<Value, String> {
    match op {
        "status" => build_status(engine).await,
        "set_policy" => handle_set_policy(engine, args).await,
        "run_gc" => handle_run_gc(engine, args).await,
        "clear_finished_transfers" => handle_clear_finished_transfers(engine, args).await,
        "clear_unpinned" => handle_clear_unpinned(engine, args).await,
        "restore_items" => handle_restore_items(engine, args).await,
        "reset_pairing_lockout" => handle_reset_pairing_lockout(engine, args).await,
        _ => Err(format!("Unsupported controls operation: {op}")),
    }
}
