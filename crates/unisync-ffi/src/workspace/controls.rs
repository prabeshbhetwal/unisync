//! Mobile storage settings and explicit maintenance operations.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use unisync_core::{
    now_unix_ms, EngineConfig, Storage, TransferStatus, UniSyncEngine, MAX_PAIRING_FAILURES,
};
use unisync_protocol::PlatformKind;
use uuid::Uuid;

const POLICY_FILE: &str = "storage_controls.json";
const DAY: u64 = 86_400_000;
const MIB: u64 = 1_048_576;
const CLEANUP_PATIENCE: Duration = Duration::from_secs(5);
const INVALID_POLICY: &str = "Use 1–365 days and 128–102400 MiB.";
const UNAVAILABLE: &str = "Saved storage settings are unreadable or unsupported.";
const LOCKED: &str = "Turn off Work Safe to manage retention across all Spaces.";
const REVIEW_AGAIN: &str = "Check your active Space and review the unpinned history again.";
// Serialize the disk commit and live update, including across view recreation.
static MAINTENANCE: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Policy {
    version: u32,
    media_ttl_days: u32,
    max_storage_mb: u32,
    #[serde(default)]
    updated_at_ms: u64,
}

impl Policy {
    fn valid(self) -> bool {
        self.version == 1
            && (1..=365).contains(&self.media_ttl_days)
            && (128..=102_400).contains(&self.max_storage_mb)
    }

    fn limits(self) -> (u64, u64) {
        (
            u64::from(self.media_ttl_days) * DAY,
            u64::from(self.max_storage_mb) * MIB,
        )
    }

    fn load(dir: &Path) -> Result<Option<Self>, &'static str> {
        let path = dir.join(POLICY_FILE);
        match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Ok(meta) if meta.is_file() && meta.len() <= 4096 => {}
            _ => return Err(UNAVAILABLE),
        }
        let file = File::open(path).map_err(|_| UNAVAILABLE)?;
        let policy: Self = serde_json::from_reader(file.take(4097)).map_err(|_| UNAVAILABLE)?;
        policy.valid().then_some(Some(policy)).ok_or(UNAVAILABLE)
    }

    fn save(self, dir: &Path) -> io::Result<()> {
        let tmp = dir.join(format!(".{POLICY_FILE}.{}.tmp", Uuid::new_v4()));
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        let result = (|| {
            file.write_all(&serde_json::to_vec(&self)?)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, dir.join(POLICY_FILE))
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
}

/// A missing, invalid or newer settings file must never shorten existing retention.
pub(crate) fn apply_persisted_config(cfg: &mut EngineConfig) {
    if let Ok(Some(policy)) = Policy::load(&cfg.data_dir) {
        (cfg.media_ttl_ms, cfg.max_storage_bytes) = policy.limits();
    }
}

// Disk footprint is distinct from the engine's budget for evictable history.
// Never follow symlinks or inventory a user-chosen downloads directory.
fn disk_bytes(path: &Path) -> Option<u64> {
    let mut pending = vec![path.to_path_buf()];
    let mut total = 0u64;
    while let Some(path) = pending.pop() {
        match path.symlink_metadata() {
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return None,
            Ok(meta) if meta.is_file() => total = total.saturating_add(meta.len()),
            Ok(meta) if meta.is_dir() => {
                for entry in fs::read_dir(path).ok()? {
                    pending.push(entry.ok()?.path());
                }
            }
            _ => {}
        }
    }
    Some(total)
}

fn status(engine: &UniSyncEngine) -> Value {
    let (dir, downloads) = engine.storage_directories();
    let policy = Policy::load(&dir);
    let spaces = engine.get_spaces_state();
    let work_safe = spaces.work_safe;
    let storage = if work_safe {
        Value::Null
    } else {
        let database = ["unisync.db", "unisync.db-wal", "unisync.db-shm"]
            .into_iter()
            .try_fold(0u64, |sum, file| {
                disk_bytes(&dir.join(file)).map(|len| sum.saturating_add(len))
            });
        let received = (downloads == dir.join("received-files"))
            .then(|| disk_bytes(&downloads))
            .flatten();
        json!({
            "database_bytes": database,
            "blobs_bytes": disk_bytes(&dir.join("blobs")),
            "clipboard_cache_bytes": disk_bytes(&dir.join("clipboard-downloads")),
            "received_transfers_bytes": received,
        })
    };
    // Mirror the same default_for + apply_persisted_config sequence used at mobile startup.
    let settings = match policy {
        Ok(Some(saved)) => json!(saved),
        Ok(None) => {
            let platform = if cfg!(target_os = "ios") {
                PlatformKind::Ios
            } else {
                PlatformKind::Android
            };
            let defaults = EngineConfig::default_for(dir, String::new(), platform);
            json!({
                "media_ttl_days": defaults.media_ttl_ms / DAY,
                "max_storage_mb": defaults.max_storage_bytes / MIB,
            })
        }
        Err(_) => Value::Null,
    };
    let transfers = engine.list_transfers();
    let finished = transfers.iter().filter(|t| t.is_terminal()).count();
    let failed = transfers
        .iter()
        .filter(|t| t.status == TransferStatus::Failed)
        .count();
    json!({
        "work_safe": work_safe,
        "clear_space": Storage::local_clear_space(&spaces).map(|s| s.display_label()),
        "policy": settings,
        "storage": storage,
        "transfers": {
            "active_count": transfers.len() - finished,
            "finished_count": finished,
            "failed_count": failed,
        },
        "max_pairing_failures": MAX_PAIRING_FAILURES,
    })
}

fn apply(engine: &UniSyncEngine, op: &str, args: &Value) -> Result<Value, &'static str> {
    if op == "status" {
        return Ok(status(engine));
    }
    if op == "preview_clear_unpinned_local" {
        let (space, count, token) = engine
            .storage()
            .preview_clear_unpinned_local(&engine.get_spaces_state())
            .map_err(|_| REVIEW_AGAIN)?;
        return Ok(json!({"space": space.display_label(), "count": count, "token": token}));
    }
    if args["confirm"] != true {
        return Err("Confirm this action first.");
    }
    let mut result = match op {
        "clear_unpinned_local" => {
            let token = args["token"]
                .as_str()
                .filter(|s| s.len() == 64)
                .ok_or(REVIEW_AGAIN)?;
            let cleared = engine
                .clear_unpinned_local(token)
                .map_err(|_| REVIEW_AGAIN)?;
            json!({"cleared_count": cleared})
        }
        "set_policy" | "run_gc" => {
            if engine.get_spaces_state().work_safe {
                return Err(LOCKED);
            }
            let (dir, _) = engine.storage_directories();
            // Do not replace a file from a newer version with guessed values.
            Policy::load(&dir)?;
            if op == "set_policy" {
                let number = |field: &str| {
                    args[field]
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or(INVALID_POLICY)
                };
                let policy = Policy {
                    version: 1,
                    media_ttl_days: number("media_ttl_days")?,
                    max_storage_mb: number("max_storage_mb")?,
                    updated_at_ms: now_unix_ms(),
                };
                if !policy.valid() {
                    return Err(INVALID_POLICY);
                }
                policy
                    .save(&dir)
                    .map_err(|_| "Could not save storage settings.")?;
                let (ttl, budget) = policy.limits();
                engine.set_retention_policy(ttl, budget);
                json!({"saved": true})
            } else {
                // Use the same protected-item rules as automatic GC. The independent
                // expiry worker handles expiring codes even when pinned.
                engine
                    .run_gc_within(CLEANUP_PATIENCE)
                    .map_err(|_| "Cleanup was interrupted. Refresh storage to check the result.")?
                    .ok_or("UniSync is saving or downloading a clip. Try again in a moment.")?;
                json!({"wal_checkpointed": engine.checkpoint_wal().is_ok()})
            }
        }
        "clear_finished_transfers" => {
            // A transfer can fail between displaying the prompt and tapping Clear.
            // The core forgets all terminal receipts, including resumable failures.
            if args["discard_failed"] != true {
                return Err("Confirm discarding failed transfer progress.");
            }
            let ids: Vec<_> = engine
                .list_transfers()
                .into_iter()
                .filter(|t| t.is_terminal())
                .map(|t| t.transfer_id)
                .collect();
            let cleared = engine.clear_finished_transfers();
            let remaining = ids
                .iter()
                .filter(|id| engine.get_transfer(**id).is_some())
                .count();
            json!({"cleared_count": cleared.len(), "uncleared_count": remaining, "cleared_ids": cleared})
        }
        "reset_pairing_lockout" => {
            engine.reset_pairing_lockout();
            json!({"reset": true})
        }
        _ => return Err("Unknown storage operation."),
    };
    result["status"] = status(engine);
    Ok(result)
}

pub(crate) async fn handle(
    engine: Arc<UniSyncEngine>,
    op: &str,
    args: Value,
) -> Result<Value, String> {
    let op = op.to_owned();
    tokio::task::spawn_blocking(move || {
        let _guard = MAINTENANCE.lock().unwrap_or_else(|e| e.into_inner());
        apply(&engine, &op, &args)
    })
    .await
    .map_err(|_| "Storage operation interrupted.".to_owned())?
    .map_err(str::to_owned)
}
