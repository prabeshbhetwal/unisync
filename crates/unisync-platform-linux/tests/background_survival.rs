//! Cross-platform background survival tests for `unisync-platform-linux`.
//!
//! Verifies XDG `.desktop` autostart generation, Wayland `wl-paste --watch` transient recovery
//! vs. GNOME Wayland -> XWayland fallback, poisoned self-write tracker resilience, and source
//! invariants for X11/Wayland background survival without requiring a live X11/Wayland display.

use std::ffi::OsStr;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use unisync_platform_linux::state::{
    abort_global_self_write, begin_global_self_write, global_self_write_tracker,
    WAYLAND_WATCH_MAX_RETRY_BACKOFF, WAYLAND_WATCH_MIN_RETRY_BACKOFF,
};
use unisync_platform_linux::{
    effective_clipboard_backend, render_xdg_autostart_desktop_entry, wayland_watch_proven_healthy,
    DisplayBackend, WaylandWatchExitKind, WaylandWatchPolicy,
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
    assert!(escaped.contains("Exec=\"/opt/My Apps/UniSync 100%%/\\$bin/unisync\" --minimized\n"));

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
    // to Tauri's main window) and cleans up / invalidates its cached handle on disconnect, panic,
    // or ack timeout so background writes always auto-recover.
    assert!(x11_src.contains("struct OwnerSlotGuard"));
    assert!(x11_src.contains("invalidate_owner_if_matching(handle.shared.owner_window)"));
    assert!(x11_src.contains("screen.root"));
    assert!(x11_src.contains("xfixes_select_selection_input"));

    // Wayland watcher classifies stderr on exit, proves real health before resetting backoff,
    // and reaps child + reader thread cleanly on Drop.
    assert!(wayland_src.contains("WaylandWatchExitKind::CompositorUnsupported"));
    assert!(wayland_src.contains("WaylandWatchExitKind::Transient"));
    assert!(wayland_src.contains("observed_real_event"));
    assert!(wayland_src.contains("pub fn is_proven_healthy(&self) -> bool"));
    assert!(wayland_src.contains("wayland_watch_proven_healthy("));
    assert!(wayland_src.contains("stderr_handle.take()"));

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
}
