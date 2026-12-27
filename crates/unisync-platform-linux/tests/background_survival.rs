//! Cross-platform background survival tests for `unisync-platform-linux`.
//!
//! Verifies XDG `.desktop` autostart generation, Wayland `wl-paste --watch` transient recovery
//! vs. GNOME Wayland -> XWayland fallback, poisoned self-write tracker resilience, and source
//! invariants for X11/Wayland background survival without requiring a live X11/Wayland display.

use std::ffi::OsStr;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};
use unisync_platform_linux::state::{
    abort_global_self_write, begin_global_self_write, global_self_write_tracker,
    WAYLAND_WATCH_MAX_RETRY_BACKOFF, WAYLAND_WATCH_MIN_RETRY_BACKOFF,
};
use unisync_platform_linux::{
    classify_wayland_watch_stderr, effective_clipboard_backend,
    render_xdg_autostart_desktop_entry, wayland_watch_proven_healthy, DisplayBackend,
    WaylandWatchExitKind, WaylandWatchPolicy, X11OwnerGenerationFence,
};

fn read_linux_src(rel: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel);
    fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()))
}

#[test]
fn xdg_autostart_desktop_entry_includes_background_tray_keys_and_rejects_bad_paths() {
    let rendered = render_xdg_autostart_desktop_entry("/usr/bin/unisync-desktop")
        .expect("valid exec path should render desktop entry");
    assert!(rendered.starts_with("[Desktop Entry]\n"));
    assert!(rendered.contains("Type=Application\n"));
    assert!(rendered.contains("Exec=/usr/bin/unisync-desktop --minimized\n"));
    assert!(rendered.contains("Terminal=false\n"));
    assert!(rendered.contains("StartupNotify=false\n"));
    assert!(rendered.contains("Hidden=false\n"));
    assert!(rendered.contains("X-GNOME-Autostart-enabled=true\n"));
    assert!(rendered.contains("X-KDE-autostart-after=panel\n"));

    let escaped = render_xdg_autostart_desktop_entry("/opt/My Apps/UniSync 100%/$bin/unisync")
        .expect("special-char path should escape safely");
    assert!(escaped
        .lines()
        .any(|line| line == r#"Exec="/opt/My Apps/UniSync 100%%/\\$bin/unisync" --minimized"#));

    // Already-minimized exec path must not duplicate `--minimized`.
    let already_min = render_xdg_autostart_desktop_entry("/usr/bin/unisync --minimized")
        .expect("already-minimized path should succeed");
    assert!(already_min.contains("Exec=/usr/bin/unisync --minimized\n"));
    assert!(!already_min.contains("--minimized --minimized"));

    // Empty / whitespace / control-character paths must be rejected cleanly.
    assert!(render_xdg_autostart_desktop_entry("").is_err());
    assert!(render_xdg_autostart_desktop_entry("   \t  ").is_err());
    assert!(render_xdg_autostart_desktop_entry("/usr/bin/unisync\nExec=evil").is_err());
    assert!(render_xdg_autostart_desktop_entry("/usr/bin/unisync\r").is_err());
    assert!(render_xdg_autostart_desktop_entry("/usr/bin/unisync\0").is_err());
}

#[test]
fn wayland_watch_policy_recovers_after_transient_exits_and_latches_only_unsupported_compositors() {
    let mut policy = WaylandWatchPolicy::new();
    let t0 = Instant::now();

    // Healthy start permitted immediately.
    assert!(policy.can_start(Some("wayland-0"), t0));
    assert!(!policy.is_compositor_unsupported(Some("wayland-0")));

    // Synthetic startup ticks before a real event or min uptime must NOT qualify as healthy.
    assert!(!wayland_watch_proven_healthy(false, Duration::ZERO));
    assert!(!wayland_watch_proven_healthy(
        false,
        WAYLAND_WATCH_MIN_RETRY_BACKOFF - Duration::from_millis(1)
    ));
    assert!(wayland_watch_proven_healthy(
        false,
        WAYLAND_WATCH_MIN_RETRY_BACKOFF
    ));
    assert!(wayland_watch_proven_healthy(
        true,
        Duration::from_millis(1)
    ));

    // Transient exits (e.g. compositor reload / crash right after startup) apply bounded
    // exponential backoff even when synthetic startup polls happen immediately after spawn.
    let expected_secs = [2u64, 4, 8, 16, 30, 30];
    let mut now = t0;
    for secs in expected_secs {
        // Simulate synthetic `initial_pending` poll 5ms after spawn (no real stdout event yet):
        // must NOT reset backoff!
        if wayland_watch_proven_healthy(false, Duration::from_millis(5)) {
            policy.record_healthy_event();
        }
        let delay = policy
            .record_exit(Some("wayland-0"), WaylandWatchExitKind::Transient, now)
            .expect("transient exit must schedule a retry delay");
        assert_eq!(delay, Duration::from_secs(secs));
        assert!(delay >= WAYLAND_WATCH_MIN_RETRY_BACKOFF);
        assert!(delay <= WAYLAND_WATCH_MAX_RETRY_BACKOFF);
        assert!(!policy.is_compositor_unsupported(Some("wayland-0")));
        assert!(!policy.can_start(Some("wayland-0"), now));
        assert!(policy.can_start(Some("wayland-0"), now + delay));
        now += delay;
    }

    // Once the watcher either stays alive >= min backoff OR emits a real stdout event, backoff resets.
    assert!(wayland_watch_proven_healthy(
        false,
        WAYLAND_WATCH_MIN_RETRY_BACKOFF
    ));
    policy.record_healthy_event();
    let reset_delay = policy
        .record_exit(Some("wayland-0"), WaylandWatchExitKind::Transient, now)
        .expect("transient delay after reset");
    assert_eq!(reset_delay, WAYLAND_WATCH_MIN_RETRY_BACKOFF);

    // Explicit CompositorUnsupported latches for `wayland-0` (no repeated spawn churn)...
    assert_eq!(
        policy.record_exit(
            Some("wayland-0"),
            WaylandWatchExitKind::CompositorUnsupported,
            now
        ),
        None
    );
    assert!(policy.is_compositor_unsupported(Some("wayland-0")));
    assert!(!policy.can_start(Some("wayland-0"), now + Duration::from_secs(3600)));

    // ...but resets automatically if the user's WAYLAND_DISPLAY session changes!
    assert!(!policy.is_compositor_unsupported(Some("wayland-1")));
    assert!(policy.can_start(Some("wayland-1"), now));
}

#[test]
fn effective_clipboard_backend_routes_unsupported_wayland_to_xwayland_when_display_present() {
    let wl = Some(OsStr::new("wayland-0"));
    let x11 = Some(OsStr::new(":0"));
    let empty = Some(OsStr::new(""));

    // Healthy Wayland stays on Wayland.
    assert_eq!(
        effective_clipboard_backend(wl, x11, false),
        Some(DisplayBackend::Wayland)
    );
    // Unsupported Wayland (e.g. GNOME Mutter) with XWayland DISPLAY switches cleanly to X11.
    assert_eq!(
        effective_clipboard_backend(wl, x11, true),
        Some(DisplayBackend::X11)
    );
    // Unsupported Wayland WITHOUT XWayland DISPLAY stays on Wayland so honest error/backoff runs.
    assert_eq!(
        effective_clipboard_backend(wl, None, true),
        Some(DisplayBackend::Wayland)
    );
    assert_eq!(
        effective_clipboard_backend(wl, empty, true),
        Some(DisplayBackend::Wayland)
    );
    // Pure X11 session selects X11 regardless of flag.
    assert_eq!(
        effective_clipboard_backend(None, x11, false),
        Some(DisplayBackend::X11)
    );
    assert_eq!(
        effective_clipboard_backend(empty, x11, true),
        Some(DisplayBackend::X11)
    );
    // Headless environment with neither display set returns None.
    assert_eq!(effective_clipboard_backend(None, None, false), None);
    assert_eq!(effective_clipboard_backend(empty, empty, true), None);
}

#[test]
fn global_self_write_tracker_survives_mutex_poisoning() {
    // Poisoning the global tracker in a panicking thread must never panic background workers.
    let _ = std::thread::spawn(|| {
        let _guard = global_self_write_tracker().lock().unwrap_or_else(|e| e.into_inner());
        panic!("simulated panic while holding global self-write tracker");
    })
    .join();

    let gen = begin_global_self_write("background-survival-check");
    assert!(gen > 0);
    abort_global_self_write(gen);
}

#[test]
fn linux_background_survival_source_contracts_hold() {
    let x11_src = read_linux_src("src/x11_backend.rs");
    let wayland_src = read_linux_src("src/wayland_backend.rs");
    let desktop_src = read_linux_src("src/desktop.rs");
    let lib_src = read_linux_src("src/lib.rs");

    // X11 selection owner creates its own independent unmapped window on screen.root (never tied
    // to Tauri's main window), fences & cancels timed-out or replaced owner threads BEFORE
    // dropping cached handles, and destroys the owner window on exit so a delayed old owner
    // can never reclaim CLIPBOARD after timeout.
    assert!(x11_src.contains("struct OwnerSlotGuard"));
    assert!(x11_src.contains("invalidate_owner_if_matching(&handle.shared)"));
    assert!(x11_src.contains("X11OwnerGenerationFence"));
    assert!(x11_src.contains("X11CommandQueue"));
    assert!(x11_src.contains("shared.queue.pop_next()"));
    assert!(x11_src.contains("self.queue.cancel_and_drain()"));
    assert!(
        !x11_src.contains("while let Some(cmd) = lock_unpoisoned(&shared.pending).pop_front()"),
        "X11 owner loop must NEVER hold queue MutexGuard across blocking X11 I/O"
    );
    assert!(x11_src.contains("handle.cancel_and_wake()"));
    assert!(x11_src.contains("can_claim_selection()"));
    assert!(x11_src.contains("can_execute_write("));
    assert!(x11_src.contains("destroy_window(shared.window())"));
    assert!(x11_src.contains("screen.root"));
    assert!(x11_src.contains("xfixes_select_selection_input"));
    assert!(x11_src.contains("pub fn clear_x11_if_matches(expected: &str)"));
    assert!(x11_src.contains("handle.shared.wake.notify_one()"));
    assert!(!x11_src.contains("wake_conn"));
    assert!(!x11_src.contains("set_selection_owner(NONE"));

    // Wayland watcher classifies stderr on exit via shared classifier, proves real health before
    // resetting backoff, and reaps child + reader thread cleanly on Drop.
    assert!(wayland_src.contains("classify_wayland_watch_stderr(&stderr)"));
    assert!(wayland_src.contains("WaylandWatchExitKind::Transient"));
    assert!(wayland_src.contains("observed_real_event"));
    assert!(wayland_src.contains("pub fn is_proven_healthy(&self) -> bool"));
    assert!(wayland_src.contains("wayland_watch_proven_healthy("));
    assert!(wayland_src.contains("stderr_handle.take()"));
    assert!(wayland_src.contains("\"--foreground\""));
    assert!(!wayland_src.contains("\"--clear\""));
    assert!(!wayland_src.contains("read_wayland_plain_text"));

    // Desktop autostart uses atomic temp-file + rename write via validated renderer.
    assert!(desktop_src.contains("render_xdg_autostart_desktop_entry"));
    assert!(desktop_src.contains("unisync.desktop.tmp"));
    assert!(desktop_src.contains("std::fs::rename"));

    // Monitor loop uses effective_clipboard_backend_live + WaylandWatchPolicy + proven health
    // gating so GNOME Wayland switches to XWayland XFixes instead of polling failing wl-paste
    // 4x/sec forever and startup synthetic ticks never prematurely reset transient backoff.
    assert!(lib_src.contains("effective_clipboard_backend_live()"));
    assert!(lib_src.contains("WaylandWatchPolicy::new()"));
    assert!(lib_src.contains("mark_wayland_data_control_unsupported()"));
    assert!(lib_src.contains("if watcher.is_proven_healthy()"));
    assert!(lib_src.contains("struct AbortOnDrop"));
    assert!(lib_src.contains("let mut active_prepare = AbortOnDrop(None);"));
    // H2: passive RemotePaste policy skips replicated OTP items before prepare and commit.
    assert!(lib_src.contains("if record.otp_info.is_some()"));
    assert!(lib_src.contains("otp_managed_by_desktop_worker"));
    // M4: crate root exports real Linux clipboard clear_clipboard_if_matches.
    assert!(lib_src.contains(
        "pub fn clear_clipboard_if_matches(expected: &str) -> Result<bool, LinuxPlatformError>"
    ));
    assert!(lib_src.contains("pub fn write_otp_to_clipboard(code: &str)"));
    assert!(lib_src.contains("wayland_backend::OtpProvider::start(code)"));
    assert!(lib_src.contains("provider.release()"));
}

#[test]
fn wayland_watch_upstream_gnome_diagnostic_latches_unsupported_while_transient_retries() {
    let mut policy = WaylandWatchPolicy::new();
    let t0 = Instant::now();

    // Transient stderr outputs must keep watch recoverable (never latch CompositorUnsupported).
    for transient in [
        "Failed to connect to a Wayland display\n",
        "wl-paste: write error: Broken pipe\n",
        "The Wayland connection broke. Did the Wayland compositor die?",
        "",
    ] {
        let kind = classify_wayland_watch_stderr(transient);
        assert_eq!(kind, WaylandWatchExitKind::Transient);
        assert!(policy.record_exit(Some("wayland-0"), kind, t0).is_some());
        assert!(!policy.is_compositor_unsupported(Some("wayland-0")));
    }

    // Exact upstream `wl-clipboard` GNOME Wayland diagnostic latches CompositorUnsupported
    // immediately so the monitor switches cleanly to XWayland.
    let gnome_kind = classify_wayland_watch_stderr(
        "Compositor doesn't support the wlr-data-control protocol\n",
    );
    assert_eq!(gnome_kind, WaylandWatchExitKind::CompositorUnsupported);
    assert_eq!(policy.record_exit(Some("wayland-0"), gnome_kind, t0), None);
    assert!(policy.is_compositor_unsupported(Some("wayland-0")));
    assert_eq!(
        effective_clipboard_backend(
            Some(OsStr::new("wayland-0")),
            Some(OsStr::new(":0")),
            policy.is_compositor_unsupported(Some("wayland-0")),
        ),
        Some(DisplayBackend::X11)
    );
}

#[test]
fn x11_delayed_old_owner_thread_never_reclaims_selection_after_timeout_cancel() {
    let fence = X11OwnerGenerationFence::new();
    let old_owner = fence.issue();
    let old_cmd_cancelled = Arc::new(AtomicBool::new(false));
    let timeout_done = Arc::new(Barrier::new(2));

    let delayed_owner = Arc::clone(&old_owner);
    let delayed_cmd = Arc::clone(&old_cmd_cancelled);
    let wait_for_timeout = Arc::clone(&timeout_done);
    let old_thread = std::thread::spawn(move || {
        // Simulate a stalled X11 owner thread unblocking ONLY after the 3s timeout already
        // cancelled it and started a replacement owner.
        wait_for_timeout.wait();
        let allowed_to_claim = delayed_owner.can_execute_write(&delayed_cmd);
        let owner_still_live = delayed_owner.can_claim_selection();
        // Owner cleanup path idempotently cancels on exit.
        delayed_owner.cancel();
        (allowed_to_claim, owner_still_live)
    });

    // Timeout path cancels command and owner BEFORE replacing the handle.
    old_cmd_cancelled.store(true, Ordering::Release);
    old_owner.cancel();
    let new_owner = fence.issue();
    let new_cmd_cancelled = Arc::new(AtomicBool::new(false));
    assert!(new_owner.can_execute_write(&new_cmd_cancelled));

    // Release delayed old owner thread and verify it refuses to reclaim selection AND leaves
    // the replacement owner unaffected.
    timeout_done.wait();
    let (old_allowed, old_live) = old_thread.join().expect("old owner thread must not panic");
    assert!(!old_allowed, "delayed old owner must NEVER claim CLIPBOARD after timeout");
    assert!(!old_live, "cancelled old owner must exit cleanly");
    assert!(
        new_owner.can_execute_write(&new_cmd_cancelled),
        "old owner cleanup must never disturb the replacement owner generation"
    );
}
