//! macOS App Nap prevention (`NSProcessInfo.processInfo.beginActivity`) and RAII lifecycle guard.
//!
//! Prevents macOS from suspending or coalescing background timers, network sync, clipboard polling,
//! OTP delivery, and WebView events when all UniSync windows are closed or hidden to the menu bar,
//! while still permitting normal idle system sleep (`.userInitiatedAllowingIdleSystemSleep` +
//! `.latencyCritical`).
//!
//! Pure-Rust handle table, reason normalization, and RAII guard logic compile unconditionally on
//! every target so lifecycle, concurrency, and idempotency invariants are unit-tested on Windows,
//! Linux, and macOS alike.

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

/// Default human-readable reason passed to `NSProcessInfo.beginActivity` when a caller supplies
/// an empty, whitespace-only, or invalid reason string.
pub const DEFAULT_BACKGROUND_ACTIVITY_REASON: &str = "UniSync continuous background sync";

/// Sentinel handle representing an inactive, invalid, or already-ended activity assertion.
pub const INVALID_ACTIVITY_HANDLE: u64 = 0;

/// Normalizes a macOS App Nap activity reason string, trimming surrounding whitespace and falling
/// back to [`DEFAULT_BACKGROUND_ACTIVITY_REASON`] when empty.
pub fn normalize_activity_reason(reason: &str) -> &str {
    let trimmed = reason.trim();
    if trimmed.is_empty() {
        DEFAULT_BACKGROUND_ACTIVITY_REASON
    } else {
        trimmed
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|err| err.into_inner())
}

#[derive(Debug)]
struct HandleTableInner<T> {
    next_handle: u64,
    entries: HashMap<u64, T>,
}

/// Thread-safe handle table mirroring the Swift `NSLock`-protected `BackgroundActivityRegistry`.
///
/// Guarantees:
/// - Handle [`INVALID_ACTIVITY_HANDLE`] (`0`) is never allocated, even across `u64::MAX` wraparound.
/// - Removing `0`, unknown handles, or already-ended handles is a safe no-op returning `None`.
/// - Poison-safe under panics.
#[derive(Debug)]
pub struct ActivityHandleTable<T> {
    inner: Mutex<HandleTableInner<T>>,
}

impl<T> Default for ActivityHandleTable<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> ActivityHandleTable<T> {
    /// Creates an empty handle table starting allocation at handle `1`.
    pub fn new() -> Self {
        Self::with_initial_handle(1)
    }

    /// Creates an empty handle table starting allocation at `initial_handle` (skipping `0`).
    pub fn with_initial_handle(initial_handle: u64) -> Self {
        Self {
            inner: Mutex::new(HandleTableInner {
                next_handle: if initial_handle == INVALID_ACTIVITY_HANDLE {
                    1
                } else {
                    initial_handle
                },
                entries: HashMap::new(),
            }),
        }
    }

    /// Inserts `value` and returns its unique non-zero handle.
    pub fn insert(&self, value: T) -> u64 {
        let mut guard = lock_unpoisoned(&self.inner);
        while guard.next_handle == INVALID_ACTIVITY_HANDLE
            || guard.entries.contains_key(&guard.next_handle)
        {
            guard.next_handle = guard.next_handle.wrapping_add(1);
        }
        let handle = guard.next_handle;
        guard.next_handle = guard.next_handle.wrapping_add(1);
        guard.entries.insert(handle, value);
        handle
    }

    /// Removes and returns the value associated with `handle`, or `None` if `handle == 0` or absent.
    pub fn remove(&self, handle: u64) -> Option<T> {
        if handle == INVALID_ACTIVITY_HANDLE {
            return None;
        }
        lock_unpoisoned(&self.inner).entries.remove(&handle)
    }

    /// Returns `true` if `handle` is currently active in the table.
    pub fn contains(&self, handle: u64) -> bool {
        if handle == INVALID_ACTIVITY_HANDLE {
            return false;
        }
        lock_unpoisoned(&self.inner).entries.contains_key(&handle)
    }

    /// Returns the number of currently active handles.
    pub fn active_count(&self) -> usize {
        lock_unpoisoned(&self.inner).entries.len()
    }
}

/// Begins a macOS `NSProcessInfo` background activity assertion with
/// `[.userInitiatedAllowingIdleSystemSleep, .latencyCritical]` to disable App Nap and timer
/// coalescing while allowing normal idle system sleep.
///
/// Returns an opaque non-zero handle that must be ended with [`end_background_activity`] (prefer
/// [`BackgroundActivityGuard`] for panic-safe RAII cleanup).
#[cfg(target_os = "macos")]
pub fn begin_background_activity(reason: &str) -> u64 {
    let effective = normalize_activity_reason(reason);
    unsafe {
        crate::ffi::unisync_macos_begin_background_activity(effective.as_ptr(), effective.len())
    }
}

/// Ends a macOS App Nap prevention activity assertion previously started by
/// [`begin_background_activity`].
///
/// Safe and idempotent: returns `false` without side effects if `handle` is `0`, unknown, or
/// already ended.
#[cfg(target_os = "macos")]
pub fn end_background_activity(handle: u64) -> bool {
    if handle == INVALID_ACTIVITY_HANDLE {
        return false;
    }
    unsafe { crate::ffi::unisync_macos_end_background_activity(handle) }
}

/// Returns the number of active App Nap prevention activity assertions currently held in the
/// Swift `BackgroundActivityRegistry` handle table.
#[cfg(target_os = "macos")]
pub fn active_background_activity_count() -> u64 {
    unsafe { crate::ffi::unisync_macos_background_activity_active_count() }
}

/// Panic-safe, thread-safe (`Send + Sync`) RAII guard holding a macOS `NSProcessInfo` App Nap
/// prevention assertion (`[.userInitiatedAllowingIdleSystemSleep, .latencyCritical]`).
///
/// The underlying activity assertion is ended at most once via [`Self::end`], [`Self::release`],
/// or [`Drop`]. Concurrent calls to [`Self::end`] are serialized atomically so the native end
/// callback executes exactly once.
pub struct BackgroundActivityGuard {
    handle: AtomicU64,
    reason: String,
    release_fn: fn(u64) -> bool,
}

impl BackgroundActivityGuard {
    /// Begins a macOS App Nap prevention assertion with `reason` and returns an RAII guard that
    /// ends it automatically on drop.
    #[cfg(target_os = "macos")]
    pub fn begin(reason: &str) -> Self {
        Self::with_backend(reason, begin_background_activity, end_background_activity)
    }

    /// Begins a macOS App Nap prevention assertion using [`DEFAULT_BACKGROUND_ACTIVITY_REASON`].
    #[cfg(target_os = "macos")]
    pub fn begin_default() -> Self {
        Self::begin(DEFAULT_BACKGROUND_ACTIVITY_REASON)
    }

    /// Constructs a guard using explicit begin/end hooks. Exposed for deterministic cross-platform
    /// unit and contract testing without requiring AppKit/Foundation FFI.
    pub fn with_backend(
        reason: &str,
        begin_fn: impl FnOnce(&str) -> u64,
        release_fn: fn(u64) -> bool,
    ) -> Self {
        let effective = normalize_activity_reason(reason);
        let handle = begin_fn(effective);
        Self {
            handle: AtomicU64::new(handle),
            reason: effective.to_string(),
            release_fn,
        }
    }

    /// Returns the currently held handle, or [`INVALID_ACTIVITY_HANDLE`] (`0`) if already ended.
    pub fn handle(&self) -> u64 {
        self.handle.load(Ordering::Acquire)
    }

    /// Returns the normalized activity reason string.
    pub fn reason(&self) -> &str {
        &self.reason
    }

    /// Returns `true` if this guard still holds an active, un-ended handle.
    pub fn is_active(&self) -> bool {
        self.handle() != INVALID_ACTIVITY_HANDLE
    }

    /// Explicitly ends the activity assertion if still active.
    ///
    /// Strictly idempotent and thread-safe: returns `true` only if this call transitioned the
    /// guard from active to ended and the backend confirmed release; subsequent calls and `Drop`
    /// are no-ops returning `false`.
    pub fn end(&self) -> bool {
        let handle = self
            .handle
            .swap(INVALID_ACTIVITY_HANDLE, Ordering::AcqRel);
        if handle == INVALID_ACTIVITY_HANDLE {
            return false;
        }
        let release_fn = self.release_fn;
        std::panic::catch_unwind(move || release_fn(handle)).unwrap_or(false)
    }

    /// Consumes the guard and explicitly ends its activity assertion.
    pub fn release(self) -> bool {
        self.end()
    }
}

impl Drop for BackgroundActivityGuard {
    fn drop(&mut self) {
        let _ = self.end();
    }
}

impl fmt::Debug for BackgroundActivityGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BackgroundActivityGuard")
            .field("handle", &self.handle())
            .field("active", &self.is_active())
            .field("reason", &self.reason)
            .finish()
    }
}
