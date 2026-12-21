//! Cross-platform contract and unit tests for macOS App Nap prevention (`NSProcessInfo`
//! activity assertions) and Swift/Rust FFI parity.
//!
//! Runs on Windows, Linux, and macOS so FFI symbol drift, RAII guard bugs, concurrency hazards,
//! and Swift 6 App Nap configuration regressions are caught immediately on every host OS.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex, OnceLock};
use unisync_platform_macos::{
    normalize_activity_reason, ActivityHandleTable, BackgroundActivityGuard,
    DEFAULT_BACKGROUND_ACTIVITY_REASON, INVALID_ACTIVITY_HANDLE,
};

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read_crate_file(rel: &str) -> String {
    let path = manifest_dir().join(rel);
    fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()))
}

/// Extracts all `extern "C"` function names declared in `src/ffi.rs`.
fn extract_rust_extern_c_symbols(ffi_src: &str) -> Vec<String> {
    let start = ffi_src
        .find("extern \"C\"")
        .expect("src/ffi.rs must contain an `extern \"C\"` block");
    let after_extern = &ffi_src[start..];
    let open_brace = after_extern
        .find('{')
        .expect("`extern \"C\"` block must open with `{`");
    let body = &after_extern[open_brace + 1..];

    let mut depth = 1usize;
    let mut block_end = body.len();
    for (idx, ch) in body.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    block_end = idx;
                    break;
                }
            }
            _ => {}
        }
    }
    let extern_block = &body[..block_end];

    let mut symbols = Vec::new();
    for line in extern_block.lines() {
        let trimmed = line.trim();
        let rest = trimmed
            .strip_prefix("pub fn ")
            .or_else(|| trimmed.strip_prefix("fn "));
        if let Some(after_fn) = rest {
            let name: String = after_fn
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                symbols.push(name);
            }
        }
    }
    symbols
}

/// Extracts all `@_cdecl("...")` exported symbol names from `swift/MacosApi.swift`.
fn extract_swift_cdecl_symbols(swift_src: &str) -> Vec<String> {
    let mut symbols = Vec::new();
    let needle = "@_cdecl(\"";
    let mut slice = swift_src;
    while let Some(idx) = slice.find(needle) {
        let after = &slice[idx + needle.len()..];
        let Some(end_quote) = after.find('"') else {
            break;
        };
        let sym = &after[..end_quote];
        if !sym.is_empty() {
            symbols.push(sym.to_string());
        }
        slice = &after[end_quote + 1..];
    }
    symbols
}

#[test]
fn swift_rust_ffi_symbol_parity_and_app_nap_contract() {
    let ffi_src = read_crate_file("src/ffi.rs");
    let swift_src = read_crate_file("swift/MacosApi.swift");
    let build_rs = read_crate_file("build.rs");

    let rust_syms = extract_rust_extern_c_symbols(&ffi_src);
    let swift_syms = extract_swift_cdecl_symbols(&swift_src);

    assert!(
        rust_syms.len() >= 25,
        "expected full Rust FFI table in src/ffi.rs, found only {} symbols",
        rust_syms.len()
    );

    let swift_set: HashSet<&str> = swift_syms.iter().map(String::as_str).collect();
    let rust_set: HashSet<&str> = rust_syms.iter().map(String::as_str).collect();

    // No duplicate symbols in either declaration table.
    assert_eq!(
        rust_syms.len(),
        rust_set.len(),
        "duplicate extern \"C\" symbol detected in src/ffi.rs"
    );
    assert_eq!(
        swift_syms.len(),
        swift_set.len(),
        "duplicate @_cdecl symbol detected in swift/MacosApi.swift"
    );

    // Every Rust `extern "C"` symbol MUST exist as `@_cdecl` in Swift!
    let missing_in_swift: Vec<&str> = rust_syms
        .iter()
        .map(String::as_str)
        .filter(|sym| !swift_set.contains(sym))
        .collect();
    assert!(
        missing_in_swift.is_empty(),
        "Rust src/ffi.rs declares symbols missing from swift/MacosApi.swift: {missing_in_swift:?}"
    );

    // Keep the original, pre-URL C entry point available to older callers. All
    // other Swift exports must have a matching declaration in the Rust bridge.
    let swift_only: HashSet<_> = swift_set.difference(&rust_set).copied().collect();
    assert_eq!(swift_only, HashSet::from(["unisync_macos_pb_write_text"]));

    // Required App Nap symbols must be declared on both sides with matching u64/UInt64 + bool/Bool ABI.
    for required in [
        "unisync_macos_begin_background_activity",
        "unisync_macos_end_background_activity",
        "unisync_macos_background_activity_active_count",
    ] {
        assert!(
            rust_set.contains(required),
            "src/ffi.rs missing required App Nap symbol {required}"
        );
        assert!(
            swift_set.contains(required),
            "swift/MacosApi.swift missing required App Nap symbol {required}"
        );
    }

    // Verify exact C-ABI types on the Rust side (no raw pointer UAF risk).
    assert!(
        ffi_src.contains("pub fn unisync_macos_begin_background_activity(\n        reason_ptr: *const u8,\n        reason_len: usize,\n    ) -> u64;"),
        "unisync_macos_begin_background_activity must return u64 handle"
    );
    assert!(
        ffi_src.contains("pub fn unisync_macos_end_background_activity(handle: u64) -> bool;"),
        "unisync_macos_end_background_activity must accept u64 handle and return bool"
    );
    assert!(
        ffi_src.contains("pub fn unisync_macos_background_activity_active_count() -> u64;"),
        "unisync_macos_background_activity_active_count must return u64"
    );

    // Verify Swift 6 App Nap implementation contract.
    assert!(
        swift_src.contains("ProcessInfo.processInfo.beginActivity("),
        "Swift bridge must invoke ProcessInfo.processInfo.beginActivity"
    );
    assert!(
        swift_src.contains(".userInitiatedAllowingIdleSystemSleep"),
        "Swift App Nap assertion must include .userInitiatedAllowingIdleSystemSleep"
    );
    assert!(
        swift_src.contains(".latencyCritical"),
        "Swift App Nap assertion must include .latencyCritical to prevent timer coalescing"
    );
    assert!(
        swift_src.contains("ProcessInfo.processInfo.endActivity("),
        "Swift bridge must release activity assertions with ProcessInfo.processInfo.endActivity"
    );
    assert!(
        swift_src.contains("private final class BackgroundActivityRegistry: @unchecked Sendable"),
        "Swift App Nap handle table must be Swift 6 concurrency-safe"
    );
    assert!(
        swift_src.contains("private let lock = NSLock()"),
        "Swift App Nap handle table must be protected by NSLock"
    );
    assert!(
        swift_src.contains("private var activeTokens: [UInt64: NSObjectProtocol] = [:]"),
        "Swift App Nap handle table must map UInt64 handles to NSObjectProtocol tokens"
    );
    assert!(
        swift_src.contains("guard handle != 0 else { return false }"),
        "Swift App Nap end must safely ignore sentinel handle 0"
    );
    assert!(
        swift_src.contains("decodeActivityReason("),
        "Swift App Nap begin must safely decode UTF-8 reason bytes with fallback"
    );
    assert!(
        !swift_src.contains("ActivityTokenBox"),
        "legacy raw-Unmanaged ActivityTokenBox must be removed to prevent double-end UAF"
    );

    // Both key-only and passive HUD panels must not hide on Cmd+H / NSApp.hide(nil).
    let can_hide_false_count = swift_src.matches("panel.canHide = false").count();
    assert!(
        can_hide_false_count >= 2,
        "both key-only and passive HUD panels must set canHide = false so Cmd+H never suppresses overlays or OTP/Team arrivals (found {can_hide_false_count})"
    );

    // macOS remote paste applier must offload heavy downloads into a latest-wins cancellable child
    // task so `events.recv()` never stalls behind slow multi-MB image pulls, and must register
    // in-flight image retry state BEFORE spawning async prep so early availability events are
    // retained and retried rather than discarded.
    let clipboard_rs = read_crate_file("src/clipboard.rs");
    assert!(
        clipboard_rs.contains("struct AbortOnDrop")
            && clipboard_rs.contains("let mut active_prepare = AbortOnDrop(None);"),
        "macOS run_remote_paste_applier must use AbortOnDrop to avoid stalling event pump"
    );
    assert!(
        clipboard_rs.contains("PendingImageRetryState")
            && clipboard_rs.contains(".begin_in_flight(")
            && clipboard_rs.contains(".finish_in_flight_retryable_err(")
            && clipboard_rs.contains("PendingImage::resolve_ready_retry("),
        "macOS run_remote_paste_applier must retain availability notifications arriving before/during async prep"
    );

    // Verify build.rs still compiles Swift in Swift 6 mode and links Foundation/AppKit.
    assert!(build_rs.contains("\"-swift-version\"") && build_rs.contains("\"6\""));
    assert!(build_rs.contains("\"Foundation\"") && build_rs.contains("\"AppKit\""));
}

#[test]
fn background_activity_guard_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<BackgroundActivityGuard>();
    assert_send_sync::<ActivityHandleTable<String>>();
}

#[test]
fn reason_normalization_trims_and_falls_back_on_empty_or_whitespace() {
    assert_eq!(
        normalize_activity_reason(""),
        DEFAULT_BACKGROUND_ACTIVITY_REASON
    );
    assert_eq!(
        normalize_activity_reason("   \t\r\n  "),
        DEFAULT_BACKGROUND_ACTIVITY_REASON
    );
    assert_eq!(
        normalize_activity_reason("  UniSync OTP & File Sync  "),
        "UniSync OTP & File Sync"
    );
    assert_eq!(
        normalize_activity_reason("UniSync — background 🚀"),
        "UniSync — background 🚀"
    );
}

#[test]
fn activity_handle_table_invariants_wraparound_and_concurrency() {
    // 1. Handle 0 is never allocated, even if initial_handle == 0 or wraps past u64::MAX.
    let zero_start = ActivityHandleTable::with_initial_handle(0);
    let h_first = zero_start.insert("a");
    assert_ne!(h_first, INVALID_ACTIVITY_HANDLE);
    assert_eq!(h_first, 1);

    let wrap = ActivityHandleTable::with_initial_handle(u64::MAX);
    let h_max = wrap.insert("max");
    let h_after_wrap = wrap.insert("wrapped");
    assert_eq!(h_max, u64::MAX);
    assert_eq!(h_after_wrap, 1);
    assert_eq!(wrap.active_count(), 2);

    // Invalid, unknown, and duplicate removals are safe no-ops.
    assert_eq!(wrap.remove(INVALID_ACTIVITY_HANDLE), None);
    assert_eq!(wrap.remove(999_999), None);
    assert_eq!(wrap.remove(h_max), Some("max"));
    assert_eq!(wrap.remove(h_max), None);
    assert!(!wrap.contains(h_max));
    assert!(wrap.contains(h_after_wrap));
    assert_eq!(wrap.remove(h_after_wrap), Some("wrapped"));
    assert_eq!(wrap.active_count(), 0);

    // 2. Wraparound skips occupied handles without colliding.
    let collision = ActivityHandleTable::with_initial_handle(u64::MAX);
    let h1 = collision.insert("slot-max");
    let h2 = collision.insert("slot-1");
    assert_eq!(h1, u64::MAX);
    assert_eq!(h2, 1);
    assert_eq!(collision.remove(h1), Some("slot-max"));
    // Next handle is 2; even if we force wrap back to 1 it must skip occupied 1.
    let wrapped_again = ActivityHandleTable::with_initial_handle(1);
    assert_eq!(wrapped_again.insert("first"), 1);
    assert_eq!(wrapped_again.insert("second"), 2);

    // 3. Multi-threaded stress test: 8 threads x 250 insert/remove cycles.
    let table = Arc::new(ActivityHandleTable::<u64>::new());
    let threads: Vec<_> = (0..8u64)
        .map(|tid| {
            let tbl = Arc::clone(&table);
            std::thread::spawn(move || {
                let mut owned = Vec::with_capacity(250);
                for i in 0..250u64 {
                    let val = tid * 1000 + i;
                    let h = tbl.insert(val);
                    assert_ne!(h, INVALID_ACTIVITY_HANDLE);
                    owned.push((h, val));
                }
                for (h, val) in owned {
                    assert_eq!(tbl.remove(h), Some(val));
                    assert_eq!(tbl.remove(h), None);
                }
            })
        })
        .collect();
    for t in threads {
        t.join().expect("handle table stress thread must not panic");
    }
    assert_eq!(table.active_count(), 0);
}

fn mock_table() -> &'static ActivityHandleTable<String> {
    static TABLE: OnceLock<ActivityHandleTable<String>> = OnceLock::new();
    TABLE.get_or_init(ActivityHandleTable::new)
}

fn mock_release_count() -> &'static AtomicUsize {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    &COUNT
}

fn mock_released_handles() -> &'static Mutex<Vec<u64>> {
    static HANDLES: OnceLock<Mutex<Vec<u64>>> = OnceLock::new();
    HANDLES.get_or_init(|| Mutex::new(Vec::new()))
}

fn mock_test_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn mock_begin(reason: &str) -> u64 {
    mock_table().insert(reason.to_string())
}

fn mock_end(handle: u64) -> bool {
    mock_release_count().fetch_add(1, Ordering::SeqCst);
    mock_released_handles()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(handle);
    mock_table().remove(handle).is_some()
}

fn panicking_end(_handle: u64) -> bool {
    panic!("simulated panic during activity release")
}

#[test]
fn guard_raii_drop_explicit_end_release_and_concurrent_idempotency() {
    let _serial = mock_test_lock().lock().unwrap_or_else(|e| e.into_inner());
    mock_release_count().store(0, Ordering::SeqCst);
    mock_released_handles()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();

    // 1. Implicit RAII Drop releases handle exactly once.
    let dropped_handle;
    {
        let guard = BackgroundActivityGuard::with_backend("  ", mock_begin, mock_end);
        assert!(guard.is_active());
        assert_eq!(guard.reason(), DEFAULT_BACKGROUND_ACTIVITY_REASON);
        dropped_handle = guard.handle();
        assert_ne!(dropped_handle, INVALID_ACTIVITY_HANDLE);
        assert!(mock_table().contains(dropped_handle));
        assert!(format!("{guard:?}").contains("BackgroundActivityGuard"));
    }
    assert!(!mock_table().contains(dropped_handle));
    assert_eq!(mock_release_count().load(Ordering::SeqCst), 1);

    // 2. Explicit `end()` is idempotent and suppresses duplicate release on Drop.
    {
        let guard =
            BackgroundActivityGuard::with_backend("UniSync continuous sync", mock_begin, mock_end);
        let h = guard.handle();
        assert!(guard.is_active());
        assert!(guard.end());
        assert!(!guard.is_active());
        assert_eq!(guard.handle(), INVALID_ACTIVITY_HANDLE);
        assert!(!guard.end(), "second end() must be a no-op returning false");
        assert!(!mock_table().contains(h));
    }
    assert_eq!(
        mock_release_count().load(Ordering::SeqCst),
        2,
        "Drop after explicit end() must not invoke release callback again"
    );

    // 3. Consuming `release()` ends exactly once and does not double-release on Drop.
    let guard = BackgroundActivityGuard::with_backend("explicit release", mock_begin, mock_end);
    assert!(guard.release());
    assert_eq!(mock_release_count().load(Ordering::SeqCst), 3);

    // 4. Backend returning invalid handle 0 marks guard inactive and never calls release_fn.
    {
        let invalid = BackgroundActivityGuard::with_backend(
            "invalid",
            |_| INVALID_ACTIVITY_HANDLE,
            mock_end,
        );
        assert!(!invalid.is_active());
        assert_eq!(invalid.handle(), INVALID_ACTIVITY_HANDLE);
        assert!(!invalid.end());
    }
    assert_eq!(
        mock_release_count().load(Ordering::SeqCst),
        3,
        "invalid handle 0 must never invoke release callback"
    );

    // 5. Panic inside release callback is caught safely (panic-safe Drop).
    {
        let guard = BackgroundActivityGuard::with_backend("panic-safe", |_| 77, panicking_end);
        assert!(!guard.end());
        assert!(!guard.is_active());
    }

    // 6. Concurrent `end()` from 16 threads releases the handle EXACTLY ONCE.
    let before = mock_release_count().load(Ordering::SeqCst);
    let shared_guard = Arc::new(BackgroundActivityGuard::with_backend(
        "concurrent-end",
        mock_begin,
        mock_end,
    ));
    let barrier = Arc::new(Barrier::new(16));
    let winners = Arc::new(AtomicUsize::new(0));
    let handles: Vec<_> = (0..16)
        .map(|_| {
            let g = Arc::clone(&shared_guard);
            let b = Arc::clone(&barrier);
            let w = Arc::clone(&winners);
            std::thread::spawn(move || {
                b.wait();
                if g.end() {
                    w.fetch_add(1, Ordering::SeqCst);
                }
            })
        })
        .collect();
    for h in handles {
        h.join().expect("concurrent end thread must not panic");
    }
    drop(shared_guard);
    assert_eq!(
        winners.load(Ordering::SeqCst),
        1,
        "exactly one racing thread may release the activity handle"
    );
    assert_eq!(
        mock_release_count().load(Ordering::SeqCst),
        before + 1,
        "release callback must execute exactly once under 16-way contention + Drop"
    );
    assert_eq!(mock_table().active_count(), 0);
}

#[cfg(target_os = "macos")]
#[test]
fn live_macos_app_nap_activity_assertion_roundtrip_and_idempotency() {
    use unisync_platform_macos::{
        active_background_activity_count, begin_background_activity, end_background_activity,
    };

    let baseline = active_background_activity_count();
    assert!(!end_background_activity(INVALID_ACTIVITY_HANDLE));
    assert!(!end_background_activity(u64::MAX - 17));

    // Direct FFI begin/end + duplicate-end safety
    let h1 = begin_background_activity("UniSync live App Nap FFI test");
    assert_ne!(h1, INVALID_ACTIVITY_HANDLE);
    assert!(active_background_activity_count() > baseline);
    assert!(end_background_activity(h1));
    assert!(
        !end_background_activity(h1),
        "duplicate end_background_activity must safely return false"
    );

    // Empty reason falls back cleanly without crashing Foundation
    let h2 = begin_background_activity("   ");
    assert_ne!(h2, INVALID_ACTIVITY_HANDLE);
    assert!(end_background_activity(h2));

    // RAII guard lifecycle + explicit end + Drop idempotency
    {
        let guard = BackgroundActivityGuard::begin_default();
        assert!(guard.is_active());
        assert_eq!(guard.reason(), DEFAULT_BACKGROUND_ACTIVITY_REASON);
        assert!(active_background_activity_count() > baseline);
        assert!(guard.end());
        assert!(!guard.end());
    }
    {
        let guard = BackgroundActivityGuard::begin("UniSync live guard drop test");
        assert!(guard.is_active());
        assert!(active_background_activity_count() > baseline);
    }

    assert_eq!(active_background_activity_count(), baseline);
}
