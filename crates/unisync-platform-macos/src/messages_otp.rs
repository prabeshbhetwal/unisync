//! Opt-in read-only macOS Messages (`~/Library/Messages/chat.db`) SMS OTP watcher.
//!
//! Privacy & safety invariants:
//! - Opens `chat.db` strictly read-only (`SQLITE_OPEN_READONLY | SQLITE_OPEN_NOMUTEX | SQLITE_OPEN_URI`,
//!   `?mode=ro&immutable=0`, `busy_timeout = 1000ms`) and NEVER modifies or writes to `chat.db`.
//! - Tracks the high-water `ROWID` on startup so historical messages are never replayed.
//! - Filters strictly to newly arrived incoming messages (`is_from_me = 0`).
//! - Extracts text from `message.text` OR binary `NSArchiver` (`streamtyped`) / `NSKeyedArchiver`
//!   `attributedBody` blobs (used on macOS Ventura, Sonoma, and Sequoia).
//! - Passes each newly arrived message immediately to the caller's callback as an
//!   [`OtpCaptureInput`] and NEVER stores or logs raw message bodies.

use crate::ffi;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::fs::File;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tracing::{debug, warn};
use unisync_core::OtpCaptureInput;
use unisync_protocol::OtpChannel;

const DEFAULT_POLL_INTERVAL: Duration = Duration::from_secs(1);
const BUSY_TIMEOUT_MS: c_int = 1000;
const MAX_ROWS_PER_POLL: i64 = 64;

/// Seconds between Unix epoch (`1970-01-01T00:00:00Z`) and Apple CoreData/Cocoa epoch (`2001-01-01T00:00:00Z`).
const APPLE_EPOCH_OFFSET_SECS: i64 = 978_307_200;

// SQLite C API constants (aligned with SQLite 3.x / unisync-sqlcipher).
const SQLITE_OK: c_int = 0;
const SQLITE_PERM: c_int = 3;
const SQLITE_CANTOPEN: c_int = 14;
const SQLITE_AUTH: c_int = 23;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
const SQLITE_OPEN_READONLY: c_int = 0x0000_0001;
const SQLITE_OPEN_URI: c_int = 0x0000_0040;
const SQLITE_OPEN_NOMUTEX: c_int = 0x0000_8000;

#[repr(C)]
struct sqlite3 {
    _private: [u8; 0],
}

#[repr(C)]
struct sqlite3_stmt {
    _private: [u8; 0],
}

extern "C" {
    fn sqlite3_open_v2(
        filename: *const c_char,
        pp_db: *mut *mut sqlite3,
        flags: c_int,
        z_vfs: *const c_char,
    ) -> c_int;
    fn sqlite3_close_v2(db: *mut sqlite3) -> c_int;
    fn sqlite3_busy_timeout(db: *mut sqlite3, ms: c_int) -> c_int;
    fn sqlite3_prepare_v2(
        db: *mut sqlite3,
        z_sql: *const c_char,
        n_byte: c_int,
        pp_stmt: *mut *mut sqlite3_stmt,
        pz_tail: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_bind_int64(stmt: *mut sqlite3_stmt, idx: c_int, val: i64) -> c_int;
    fn sqlite3_step(stmt: *mut sqlite3_stmt) -> c_int;
    fn sqlite3_column_int64(stmt: *mut sqlite3_stmt, i_col: c_int) -> i64;
    fn sqlite3_column_text(stmt: *mut sqlite3_stmt, i_col: c_int) -> *const u8;
    fn sqlite3_column_blob(stmt: *mut sqlite3_stmt, i_col: c_int) -> *const c_void;
    fn sqlite3_column_bytes(stmt: *mut sqlite3_stmt, i_col: c_int) -> c_int;
    fn sqlite3_finalize(stmt: *mut sqlite3_stmt) -> c_int;
    fn sqlite3_errmsg(db: *mut sqlite3) -> *const c_char;
}

/// Full Disk Access readiness status for reading `~/Library/Messages/chat.db`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessagesAccessStatus {
    Granted,
    NeedsFullDiskAccess,
    DatabaseNotFound,
}

/// Returns the default macOS Messages database path (`~/Library/Messages/chat.db`).
pub fn default_messages_db_path() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| {
        PathBuf::from(home)
            .join("Library")
            .join("Messages")
            .join("chat.db")
    })
}

/// Checks whether this process has Full Disk Access to read `~/Library/Messages/chat.db`.
pub fn check_messages_access() -> MessagesAccessStatus {
    let Some(path) = default_messages_db_path() else {
        return MessagesAccessStatus::DatabaseNotFound;
    };
    check_messages_access_at(&path)
}

/// Checks read-only SQLite access to a Messages database at an explicit path.
pub fn check_messages_access_at(path: &Path) -> MessagesAccessStatus {
    match std::fs::metadata(path) {
        Ok(_) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return MessagesAccessStatus::DatabaseNotFound;
        }
        Err(err) if err.kind() == ErrorKind::PermissionDenied => {
            return MessagesAccessStatus::NeedsFullDiskAccess;
        }
        Err(_) => return MessagesAccessStatus::NeedsFullDiskAccess,
    }

    match File::open(path) {
        Ok(_) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return MessagesAccessStatus::DatabaseNotFound;
        }
        Err(err) if err.kind() == ErrorKind::PermissionDenied => {
            return MessagesAccessStatus::NeedsFullDiskAccess;
        }
        Err(_) => return MessagesAccessStatus::NeedsFullDiskAccess,
    }

    match ReadOnlySqliteConn::open(path) {
        Ok(conn) => match conn.max_message_rowid() {
            Ok(_) => MessagesAccessStatus::Granted,
            Err(_) => MessagesAccessStatus::NeedsFullDiskAccess,
        },
        Err(OpenDbError::PermissionDenied) => MessagesAccessStatus::NeedsFullDiskAccess,
        Err(OpenDbError::Other(_)) => MessagesAccessStatus::NeedsFullDiskAccess,
    }
}

enum OpenDbError {
    PermissionDenied,
    Other(String),
}

struct ReadOnlySqliteConn {
    raw: *mut sqlite3,
}

impl ReadOnlySqliteConn {
    fn open(path: &Path) -> Result<Self, OpenDbError> {
        let uri = build_readonly_sqlite_uri(path);
        let c_uri = CString::new(uri).map_err(|_| {
            OpenDbError::Other("messages db path contains interior NUL byte".to_string())
        })?;
        let mut raw: *mut sqlite3 = ptr::null_mut();
        let flags = SQLITE_OPEN_READONLY | SQLITE_OPEN_NOMUTEX | SQLITE_OPEN_URI;
        let rc = unsafe { sqlite3_open_v2(c_uri.as_ptr(), &mut raw, flags, ptr::null()) };
        if rc != SQLITE_OK || raw.is_null() {
            let msg = if !raw.is_null() {
                let err = unsafe { sqlite_errmsg(raw) };
                unsafe { sqlite3_close_v2(raw) };
                err
            } else {
                format!("sqlite3_open_v2 failed with code {rc}")
            };
            if matches!(rc, SQLITE_PERM | SQLITE_AUTH | SQLITE_CANTOPEN) {
                return Err(OpenDbError::PermissionDenied);
            }
            return Err(OpenDbError::Other(msg));
        }
        unsafe {
            sqlite3_busy_timeout(raw, BUSY_TIMEOUT_MS);
        }
        Ok(Self { raw })
    }

    fn max_message_rowid(&self) -> Result<i64, String> {
        let stmt = PreparedStmt::prepare(
            self.raw,
            "SELECT COALESCE(MAX(ROWID), 0) FROM message",
        )?;
        match unsafe { sqlite3_step(stmt.raw) } {
            SQLITE_ROW => Ok(unsafe { sqlite3_column_int64(stmt.raw, 0) }),
            SQLITE_DONE => Ok(0),
            rc => Err(format!(
                "failed reading message high-water ROWID (rc {rc}): {}",
                unsafe { sqlite_errmsg(self.raw) }
            )),
        }
    }

    fn query_new_incoming(&self, after_rowid: i64) -> Result<(i64, Vec<OtpCaptureInput>), String> {
        let stmt = PreparedStmt::prepare(
            self.raw,
            "SELECT m.ROWID, m.text, m.attributedBody, m.date, m.is_from_me, h.id \
             FROM message m \
             LEFT JOIN handle h ON m.handle_id = h.ROWID \
             WHERE m.ROWID > ?1 \
             ORDER BY m.ROWID ASC \
             LIMIT ?2",
        )?;
        unsafe {
            if sqlite3_bind_int64(stmt.raw, 1, after_rowid) != SQLITE_OK
                || sqlite3_bind_int64(stmt.raw, 2, MAX_ROWS_PER_POLL) != SQLITE_OK
            {
                return Err(format!(
                    "failed binding query parameters: {}",
                    sqlite_errmsg(self.raw)
                ));
            }
        }

        let mut max_rowid = after_rowid;
        let mut results = Vec::new();
        loop {
            match unsafe { sqlite3_step(stmt.raw) } {
                SQLITE_ROW => {
                    let rowid = unsafe { sqlite3_column_int64(stmt.raw, 0) };
                    if rowid > max_rowid {
                        max_rowid = rowid;
                    }
                    let is_from_me = unsafe { sqlite3_column_int64(stmt.raw, 4) };
                    if is_from_me != 0 {
                        continue;
                    }

                    let plain_text = unsafe { column_string(stmt.raw, 1) }
                        .filter(|s| !s.trim().is_empty());
                    let raw_text = match plain_text {
                        Some(text) => Some(text),
                        None => unsafe { column_bytes(stmt.raw, 2) }
                            .and_then(extract_text_from_attributed_body),
                    };

                    let Some(raw_text) = raw_text else {
                        continue;
                    };
                    let raw_date = unsafe { sqlite3_column_int64(stmt.raw, 3) };
                    let sender = unsafe { column_string(stmt.raw, 5) }
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());

                    results.push(OtpCaptureInput {
                        raw_text,
                        title: None,
                        sender,
                        app_id: Some("com.apple.MobileSMS".to_string()),
                        app_name: Some("Messages".to_string()),
                        channel: OtpChannel::Sms,
                        received_at_ms: apple_message_date_to_unix_ms(raw_date),
                    });
                }
                SQLITE_DONE => break,
                rc => {
                    return Err(format!(
                        "failed stepping Messages query (rc {rc}): {}",
                        unsafe { sqlite_errmsg(self.raw) }
                    ));
                }
            }
        }
        Ok((max_rowid, results))
    }
}

impl Drop for ReadOnlySqliteConn {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe {
                sqlite3_close_v2(self.raw);
            }
            self.raw = ptr::null_mut();
        }
    }
}

struct PreparedStmt {
    raw: *mut sqlite3_stmt,
}

impl PreparedStmt {
    fn prepare(db: *mut sqlite3, sql: &str) -> Result<Self, String> {
        let c_sql = CString::new(sql).map_err(|_| "SQL contains NUL byte".to_string())?;
        let mut raw: *mut sqlite3_stmt = ptr::null_mut();
        let rc = unsafe { sqlite3_prepare_v2(db, c_sql.as_ptr(), -1, &mut raw, ptr::null_mut()) };
        if rc != SQLITE_OK || raw.is_null() {
            return Err(format!(
                "sqlite3_prepare_v2 failed (rc {rc}): {}",
                unsafe { sqlite_errmsg(db) }
            ));
        }
        Ok(Self { raw })
    }
}

impl Drop for PreparedStmt {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe {
                sqlite3_finalize(self.raw);
            }
            self.raw = ptr::null_mut();
        }
    }
}

unsafe fn sqlite_errmsg(db: *mut sqlite3) -> String {
    let ptr = sqlite3_errmsg(db);
    if ptr.is_null() {
        return "unknown sqlite error".to_string();
    }
    CStr::from_ptr(ptr).to_string_lossy().into_owned()
}

unsafe fn column_string(stmt: *mut sqlite3_stmt, col: c_int) -> Option<String> {
    let ptr = sqlite3_column_text(stmt, col);
    if ptr.is_null() {
        return None;
    }
    let len = sqlite3_column_bytes(stmt, col);
    if len <= 0 {
        return None;
    }
    let slice = std::slice::from_raw_parts(ptr, len as usize);
    Some(String::from_utf8_lossy(slice).into_owned())
}

unsafe fn column_bytes<'a>(stmt: *mut sqlite3_stmt, col: c_int) -> Option<&'a [u8]> {
    let ptr = sqlite3_column_blob(stmt, col);
    if ptr.is_null() {
        return None;
    }
    let len = sqlite3_column_bytes(stmt, col);
    if len <= 0 {
        return None;
    }
    Some(std::slice::from_raw_parts(ptr.cast::<u8>(), len as usize))
}

fn build_readonly_sqlite_uri(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut encoded = String::with_capacity(raw.len() + 32);
    encoded.push_str("file:");
    for b in raw.as_bytes() {
        match b {
            b'?' => encoded.push_str("%3F"),
            b'#' => encoded.push_str("%23"),
            b'%' => encoded.push_str("%25"),
            b' ' => encoded.push_str("%20"),
            _ => encoded.push(*b as char),
        }
    }
    encoded.push_str("?mode=ro&immutable=0");
    encoded
}

/// Converts a macOS Messages `message.date` column (nanoseconds or seconds since 2001-01-01 UTC)
/// into Unix epoch milliseconds.
pub fn apple_message_date_to_unix_ms(raw_date: i64) -> u64 {
    if raw_date <= 0 {
        return now_unix_ms();
    }
    // Modern macOS High Sierra+ stores nanoseconds since 2001-01-01 (~7e17); legacy stores seconds (~7e8).
    let unix_ms = if raw_date > 1_000_000_000_000 {
        (raw_date / 1_000_000).saturating_add(APPLE_EPOCH_OFFSET_SECS * 1_000)
    } else {
        raw_date
            .saturating_add(APPLE_EPOCH_OFFSET_SECS)
            .saturating_mul(1_000)
    };
    u64::try_from(unix_ms).unwrap_or_else(|_| now_unix_ms())
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Extracts plain text from macOS Messages `attributedBody` blobs:
/// 1. Pure-Rust parser for Apple's `NSArchiver` (`streamtyped`) binary layout used by macOS
///    Ventura, Sonoma, and Sequoia `chat.db`.
/// 2. Native Foundation `NSKeyedUnarchiver` fallback for `NSKeyedArchiver` (`bplist00`) blobs.
pub fn extract_text_from_attributed_body(blob: &[u8]) -> Option<String> {
    if blob.is_empty() {
        return None;
    }
    if let Some(text) = parse_streamtyped_nsstring(blob) {
        if !text.trim().is_empty() {
            return Some(text);
        }
    }
    // Fallback to native Foundation NSKeyedUnarchiver for keyed archives (bplist00).
    let (status, buf) = ffi::call_swift_buf(|out_ptr, out_len| unsafe {
        ffi::unisync_macos_decode_attributed_body(blob.as_ptr(), blob.len(), out_ptr, out_len)
    });
    if status == 0 {
        let text = buf.to_string_lossy();
        if !text.trim().is_empty() {
            return Some(text);
        }
    }
    None
}

/// Parses the UTF-8 string payload inside an Apple `streamtyped` (`NSArchiver`) `NSAttributedString`
/// blob without executing Objective-C code or allocating unbounded memory.
fn parse_streamtyped_nsstring(blob: &[u8]) -> Option<String> {
    // Standard layout after the `NSString` class tag:
    //   ... "NSString" <0x01> <0x94> <0x84> <0x01> '+' <typedstream-length> <utf8-bytes> <0x86> ...
    // Also support simplified markers where '+' immediately follows `NSString` metadata.
    const NSSTRING_MARKER: &[u8] = b"NSString";
    let mut search_from = 0usize;
    while let Some(rel) = find_subslice(&blob[search_from..], NSSTRING_MARKER) {
        let after_marker = search_from + rel + NSSTRING_MARKER.len();
        // Scan a small bounded header window (up to 16 bytes) for the '+' (0x2B) string marker.
        let window_end = (after_marker + 16).min(blob.len());
        if let Some(plus_offset) = blob[after_marker..window_end]
            .iter()
            .position(|&b| b == b'+')
        {
            let len_start = after_marker + plus_offset + 1;
            if let Some((byte_len, payload_start)) = decode_typedstream_length(blob, len_start) {
                let payload_end = payload_start.checked_add(byte_len)?;
                if byte_len > 0 && payload_end <= blob.len() {
                    if let Ok(s) = std::str::from_utf8(&blob[payload_start..payload_end]) {
                        let cleaned = s.trim_matches('\0').trim();
                        if !cleaned.is_empty() {
                            return Some(cleaned.to_string());
                        }
                    }
                }
            }
        }
        search_from = after_marker;
    }
    None
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Decodes Apple's typedstream integer length encoding:
/// - `< 0x80`: direct 1-byte length
/// - `0x81`: 2-byte little-endian `u16` length
/// - `0x82`: 4-byte little-endian `u32` length
/// - `0x83`: 8-byte little-endian `u64` length
fn decode_typedstream_length(blob: &[u8], pos: usize) -> Option<(usize, usize)> {
    let first = *blob.get(pos)?;
    match first {
        0x00..=0x7F => Some((first as usize, pos + 1)),
        0x81 => {
            let bytes: [u8; 2] = blob.get(pos + 1..pos + 3)?.try_into().ok()?;
            Some((u16::from_le_bytes(bytes) as usize, pos + 3))
        }
        0x82 => {
            let bytes: [u8; 4] = blob.get(pos + 1..pos + 5)?.try_into().ok()?;
            Some((u32::from_le_bytes(bytes) as usize, pos + 5))
        }
        0x83 => {
            let bytes: [u8; 8] = blob.get(pos + 1..pos + 9)?.try_into().ok()?;
            let len = usize::try_from(u64::from_le_bytes(bytes)).ok()?;
            Some((len, pos + 9))
        }
        _ => None,
    }
}

/// Stateful read-only poller for macOS Messages `chat.db`.
///
/// Tracks `last_rowid` from the moment [`MessagesOtpPoller::open`] is called so pre-existing
/// messages are never replayed. Never stores message bodies.
pub struct MessagesOtpPoller {
    db_path: PathBuf,
    last_rowid: i64,
}

impl MessagesOtpPoller {
    /// Opens `db_path` read-only and records the current high-water `ROWID` without replaying history.
    pub fn open(db_path: PathBuf) -> Result<Self, String> {
        let conn = ReadOnlySqliteConn::open(&db_path).map_err(|e| match e {
            OpenDbError::PermissionDenied => {
                "Full Disk Access is required to read Messages database".to_string()
            }
            OpenDbError::Other(msg) => msg,
        })?;
        let last_rowid = conn.max_message_rowid()?;
        Ok(Self {
            db_path,
            last_rowid,
        })
    }

    /// Returns the high-water `ROWID` currently tracked by this poller.
    pub fn last_rowid(&self) -> i64 {
        self.last_rowid
    }

    /// Polls `chat.db` read-only for newly arrived incoming messages (`ROWID > last_rowid`,
    /// `is_from_me = 0`) and advances `last_rowid`.
    pub fn poll_new_messages(&mut self) -> Result<Vec<OtpCaptureInput>, String> {
        let conn = ReadOnlySqliteConn::open(&self.db_path).map_err(|e| match e {
            OpenDbError::PermissionDenied => {
                "Full Disk Access is required to read Messages database".to_string()
            }
            OpenDbError::Other(msg) => msg,
        })?;
        let (max_rowid, inputs) = conn.query_new_incoming(self.last_rowid)?;
        self.last_rowid = max_rowid;
        Ok(inputs)
    }
}

/// Opt-in background watcher that polls `~/Library/Messages/chat.db` read-only and forwards
/// newly arrived incoming SMS/iMessage texts as [`OtpCaptureInput`] to a caller callback.
pub struct MessagesOtpWatcher {
    shutdown_tx: watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
}

impl MessagesOtpWatcher {
    /// Starts watching the default macOS Messages DB (`~/Library/Messages/chat.db`).
    pub fn start_default<F>(on_message: F) -> Result<Self, String>
    where
        F: Fn(OtpCaptureInput) + Send + Sync + 'static,
    {
        let db_path = default_messages_db_path()
            .ok_or_else(|| "unable to resolve HOME for Messages chat.db".to_string())?;
        Self::start_with_path(db_path, DEFAULT_POLL_INTERVAL, on_message)
    }

    /// Starts watching an explicit `chat.db` path with a configurable polling interval.
    pub fn start_with_path<F>(
        db_path: PathBuf,
        poll_interval: Duration,
        on_message: F,
    ) -> Result<Self, String>
    where
        F: Fn(OtpCaptureInput) + Send + Sync + 'static,
    {
        let mut poller = Some(MessagesOtpPoller::open(db_path)?);
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let callback = Arc::new(on_message);
        let interval = poll_interval.max(Duration::from_millis(100));

        let task = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            // Skip immediate tick so the first poll waits one interval after baseline capture.
            ticker.tick().await;
            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    _ = ticker.tick() => {
                        let Some(mut active_poller) = poller.take() else {
                            break;
                        };
                        // Offload synchronous read-only SQLite polling (up to 1s busy_timeout)
                        // so heavy chat.db lock contention from imagent never stalls Tokio workers.
                        let poll_res = tokio::task::spawn_blocking(move || {
                            let res = active_poller.poll_new_messages();
                            (active_poller, res)
                        })
                        .await;
                        match poll_res {
                            Ok((returned_poller, Ok(messages))) => {
                                poller = Some(returned_poller);
                                if !messages.is_empty() {
                                    debug!(count = messages.len(), "dispatched incoming Messages OTP candidates");
                                }
                                for msg in messages {
                                    callback(msg);
                                }
                            }
                            Ok((returned_poller, Err(err))) => {
                                poller = Some(returned_poller);
                                warn!(error = %err, "Messages OTP watcher poll failed");
                            }
                            Err(join_err) => {
                                warn!(error = %join_err, "Messages OTP watcher blocking poll task failed");
                                break;
                            }
                        }
                    }
                }
            }
        });

        Ok(Self {
            shutdown_tx,
            task: Some(task),
        })
    }

    /// Stops the background polling loop cleanly.
    pub async fn stop(mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for MessagesOtpWatcher {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use tempfile::tempdir;

    const SQLITE_OPEN_READWRITE: c_int = 0x0000_0002;
    const SQLITE_OPEN_CREATE: c_int = 0x0000_0004;

    extern "C" {
        fn sqlite3_exec(
            db: *mut sqlite3,
            sql: *const c_char,
            cb: Option<extern "C" fn(*mut c_void, c_int, *mut *mut c_char, *mut *mut c_char) -> c_int>,
            arg: *mut c_void,
            errmsg: *mut *mut c_char,
        ) -> c_int;
        fn sqlite3_free(ptr: *mut c_void);
        fn sqlite3_bind_text(
            stmt: *mut sqlite3_stmt,
            idx: c_int,
            val: *const c_char,
            n_bytes: c_int,
            destructor: isize,
        ) -> c_int;
        fn sqlite3_bind_blob(
            stmt: *mut sqlite3_stmt,
            idx: c_int,
            val: *const c_void,
            n_bytes: c_int,
            destructor: isize,
        ) -> c_int;
        fn sqlite3_bind_null(stmt: *mut sqlite3_stmt, idx: c_int) -> c_int;
    }

    const SQLITE_TRANSIENT: isize = -1;

    struct TestChatDb {
        raw: *mut sqlite3,
    }

    impl TestChatDb {
        fn create(path: PathBuf) -> Self {
            let c_path = CString::new(path.to_string_lossy().as_ref()).unwrap();
            let mut raw: *mut sqlite3 = ptr::null_mut();
            let rc = unsafe {
                sqlite3_open_v2(
                    c_path.as_ptr(),
                    &mut raw,
                    SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE,
                    ptr::null(),
                )
            };
            assert_eq!(rc, SQLITE_OK, "create test chat.db");
            let db = Self { raw };
            db.exec(
                "PRAGMA journal_mode=WAL;\
                 CREATE TABLE handle (ROWID INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL);\
                 CREATE TABLE message (\
                     ROWID INTEGER PRIMARY KEY AUTOINCREMENT,\
                     text TEXT,\
                     attributedBody BLOB,\
                     handle_id INTEGER,\
                     date INTEGER,\
                     is_from_me INTEGER DEFAULT 0\
                 );",
            );
            db
        }

        fn exec(&self, sql: &str) {
            let c_sql = CString::new(sql).unwrap();
            let mut errmsg: *mut c_char = ptr::null_mut();
            let rc = unsafe {
                sqlite3_exec(self.raw, c_sql.as_ptr(), None, ptr::null_mut(), &mut errmsg)
            };
            if rc != SQLITE_OK {
                let msg = if !errmsg.is_null() {
                    let s = unsafe { CStr::from_ptr(errmsg) }.to_string_lossy().into_owned();
                    unsafe { sqlite3_free(errmsg.cast()) };
                    s
                } else {
                    format!("sqlite3_exec rc={rc}")
                };
                panic!("test chat.db exec failed: {msg}");
            }
        }

        fn insert_handle(&self, id: &str) -> i64 {
            let stmt = PreparedStmt::prepare(self.raw, "INSERT INTO handle (id) VALUES (?1)").unwrap();
            unsafe {
                assert_eq!(
                    sqlite3_bind_text(
                        stmt.raw,
                        1,
                        id.as_ptr().cast(),
                        id.len() as c_int,
                        SQLITE_TRANSIENT,
                    ),
                    SQLITE_OK
                );
                assert_eq!(sqlite3_step(stmt.raw), SQLITE_DONE);
            }
            let q = PreparedStmt::prepare(self.raw, "SELECT last_insert_rowid()").unwrap();
            assert_eq!(unsafe { sqlite3_step(q.raw) }, SQLITE_ROW);
            unsafe { sqlite3_column_int64(q.raw, 0) }
        }

        fn insert_message(
            &self,
            text: Option<&str>,
            attributed_body: Option<&[u8]>,
            handle_id: i64,
            date: i64,
            is_from_me: i64,
        ) {
            let stmt = PreparedStmt::prepare(
                self.raw,
                "INSERT INTO message (text, attributedBody, handle_id, date, is_from_me) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .unwrap();
            unsafe {
                match text {
                    Some(t) => assert_eq!(
                        sqlite3_bind_text(
                            stmt.raw,
                            1,
                            t.as_ptr().cast(),
                            t.len() as c_int,
                            SQLITE_TRANSIENT,
                        ),
                        SQLITE_OK
                    ),
                    None => assert_eq!(sqlite3_bind_null(stmt.raw, 1), SQLITE_OK),
                }
                match attributed_body {
                    Some(b) => assert_eq!(
                        sqlite3_bind_blob(
                            stmt.raw,
                            2,
                            b.as_ptr().cast(),
                            b.len() as c_int,
                            SQLITE_TRANSIENT,
                        ),
                        SQLITE_OK
                    ),
                    None => assert_eq!(sqlite3_bind_null(stmt.raw, 2), SQLITE_OK),
                }
                assert_eq!(sqlite3_bind_int64(stmt.raw, 3, handle_id), SQLITE_OK);
                assert_eq!(sqlite3_bind_int64(stmt.raw, 4, date), SQLITE_OK);
                assert_eq!(sqlite3_bind_int64(stmt.raw, 5, is_from_me), SQLITE_OK);
                assert_eq!(sqlite3_step(stmt.raw), SQLITE_DONE);
            }
        }
    }

    impl Drop for TestChatDb {
        fn drop(&mut self) {
            if !self.raw.is_null() {
                unsafe {
                    sqlite3_close_v2(self.raw);
                }
                self.raw = ptr::null_mut();
            }
        }
    }

    /// Builds a realistic macOS Ventura/Sonoma/Sequoia `streamtyped` `attributedBody` blob.
    fn make_streamtyped_blob(text: &str) -> Vec<u8> {
        let mut blob = Vec::new();
        blob.extend_from_slice(b"\x04\x0bstreamtyped\x81\xe8\x03\x84\x01@\x84\x84\x84\x12NSAttributedString\x00\x84\x84\x08NSObject\x00\x85\x92\x84\x84\x84\x08NSString\x01\x94\x84\x01+");
        let bytes = text.as_bytes();
        if bytes.len() < 0x80 {
            blob.push(bytes.len() as u8);
        } else {
            blob.push(0x81);
            blob.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
        }
        blob.extend_from_slice(bytes);
        blob.extend_from_slice(b"\x86\x84\x02iI\x01\x00\x86");
        blob
    }

    #[test]
    fn extracts_short_and_long_streamtyped_attributed_body() {
        let short = "Your GitHub verification code is 482910.";
        let short_blob = make_streamtyped_blob(short);
        assert_eq!(
            extract_text_from_attributed_body(&short_blob).as_deref(),
            Some(short)
        );

        let long = "Acme Bank Security Alert: Do not share this code with anyone, including customer support representatives. Your one-time login verification code is 739204 and expires in 5 minutes.";
        assert!(long.len() >= 128);
        let long_blob = make_streamtyped_blob(long);
        assert_eq!(
            extract_text_from_attributed_body(&long_blob).as_deref(),
            Some(long)
        );
    }

    #[test]
    fn check_access_reports_missing_and_granted_correctly() {
        let dir = tempdir().unwrap();
        let missing = dir.path().join("nonexistent-chat.db");
        assert_eq!(
            check_messages_access_at(&missing),
            MessagesAccessStatus::DatabaseNotFound
        );

        let db_path = dir.path().join("chat.db");
        let _db = TestChatDb::create(db_path.clone());
        assert_eq!(
            check_messages_access_at(&db_path),
            MessagesAccessStatus::Granted
        );
    }

    #[test]
    fn poller_ignores_history_and_outgoing_and_reads_plain_plus_attributed_body() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("chat.db");
        let db = TestChatDb::create(db_path.clone());
        let github_handle = db.insert_handle("GitHub");
        let bank_handle = db.insert_handle("+18005550199");

        // Pre-existing historical message BEFORE poller starts must NEVER be replayed.
        db.insert_message(
            Some("Old GitHub verification code: 111222"),
            None,
            github_handle,
            750_000_000_000_000_000,
            0,
        );

        let mut poller = MessagesOtpPoller::open(db_path).expect("open read-only poller");
        assert_eq!(poller.last_rowid(), 1);
        assert!(poller.poll_new_messages().unwrap().is_empty());

        // 1. Outgoing message (is_from_me = 1) must be ignored.
        db.insert_message(
            Some("My code is 999888"),
            None,
            github_handle,
            750_000_001_000_000_000,
            1,
        );

        // 2. New incoming plain-text SMS.
        db.insert_message(
            Some("Your GitHub verification code is 482910"),
            None,
            github_handle,
            750_000_002_000_000_000,
            0,
        );

        // 3. New incoming macOS Ventura/Sonoma/Sequoia attributedBody-only SMS (text = NULL).
        let attr_blob = make_streamtyped_blob("Use 605318 to sign in to Chase Bank.");
        db.insert_message(
            None,
            Some(&attr_blob),
            bank_handle,
            750_000_003_000_000_000,
            0,
        );

        let captured = poller.poll_new_messages().expect("poll new messages");
        assert_eq!(captured.len(), 2);

        assert_eq!(captured[0].channel, OtpChannel::Sms);
        assert_eq!(captured[0].sender.as_deref(), Some("GitHub"));
        assert_eq!(captured[0].raw_text, "Your GitHub verification code is 482910");
        assert_eq!(captured[0].app_id.as_deref(), Some("com.apple.MobileSMS"));

        assert_eq!(captured[1].channel, OtpChannel::Sms);
        assert_eq!(captured[1].sender.as_deref(), Some("+18005550199"));
        assert_eq!(captured[1].raw_text, "Use 605318 to sign in to Chase Bank.");

        // Subsequent poll with no new rows returns empty and does not replay.
        assert_eq!(poller.last_rowid(), 4);
        assert!(poller.poll_new_messages().unwrap().is_empty());
    }

    #[tokio::test]
    async fn watcher_dispatches_only_new_incoming_messages_to_callback() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("chat.db");
        let db = TestChatDb::create(db_path.clone());
        let sender = db.insert_handle("Stripe");

        db.insert_message(
            Some("Old Stripe code 000111"),
            None,
            sender,
            750_000_000_000_000_000,
            0,
        );

        let received = Arc::new(Mutex::new(Vec::<OtpCaptureInput>::new()));
        let sink = Arc::clone(&received);
        let watcher = MessagesOtpWatcher::start_with_path(
            db_path.clone(),
            Duration::from_millis(100),
            move |input| {
                sink.lock().unwrap().push(input);
            },
        )
        .expect("start watcher");

        let attr_blob = make_streamtyped_blob("Stripe security code: 847291");
        db.insert_message(None, Some(&attr_blob), sender, 750_000_010_000_000_000, 0);

        for _ in 0..20 {
            if !received.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        watcher.stop().await;

        let items = received.lock().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].sender.as_deref(), Some("Stripe"));
        assert_eq!(items[0].raw_text, "Stripe security code: 847291");
        assert_eq!(items[0].channel, OtpChannel::Sms);
    }
}
