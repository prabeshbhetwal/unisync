//! Main-thread AppKit lifecycle self-test for UniSync Aether v5.1 non-activating `NSPanel`
//! subclasses (`UniSyncKeyOnlyPanel`, `UniSyncPassiveHudPanel`) and runtime `TaoWindow`-like
//! `NSWindow` -> `NSPanel` bridging.
//!
//! Uses `harness = false` because AppKit requires `NSWindow` / `NSPanel` instantiation on the
//! real macOS main thread (`pthread_main_np() != 0`), whereas Rust's default `libtest` runs
//! `#[test]` functions on spawned worker threads without pumping `DispatchQueue.main`.

#[cfg(target_os = "macos")]
fn main() {
    use unisync_platform_macos::{
        configure_key_only_panel, configure_non_activating_floating_panel,
        configure_passive_hud_panel, dismiss_panel, make_window_non_activating,
        run_panel_self_test, summon_key_only_panel, summon_passive_hud_panel, PlatformError,
    };

    // 1. Null-pointer guards across all panel APIs on the main thread
    unsafe {
        assert!(matches!(
            make_window_non_activating(std::ptr::null_mut()),
            Err(PlatformError::InvalidArgument(_))
        ));
        assert!(matches!(
            configure_non_activating_floating_panel(std::ptr::null_mut()),
            Err(PlatformError::InvalidArgument(_))
        ));
        assert!(matches!(
            configure_key_only_panel(std::ptr::null_mut()),
            Err(PlatformError::InvalidArgument(_))
        ));
        assert!(matches!(
            configure_passive_hud_panel(std::ptr::null_mut()),
            Err(PlatformError::InvalidArgument(_))
        ));
        assert!(matches!(
            summon_key_only_panel(std::ptr::null_mut()),
            Err(PlatformError::InvalidArgument(_))
        ));
        assert!(matches!(
            summon_passive_hud_panel(std::ptr::null_mut()),
            Err(PlatformError::InvalidArgument(_))
        ));
        assert!(matches!(
            dismiss_panel(std::ptr::null_mut()),
            Err(PlatformError::InvalidArgument(_))
        ));
    }

    // 2. Worker-thread non-deadlocking ObjC runtime self-test (simulates standard Rust `#[test]` thread)
    let worker_report = std::thread::spawn(run_panel_self_test)
        .join()
        .expect("worker thread must not panic")
        .expect("worker-thread ObjC runtime self-test must pass without deadlocking DispatchQueue.main");
    assert!(worker_report.objc_runtime_verified);
    assert!(!worker_report.live_appkit_verified);
    assert_eq!(
        worker_report.ns_window_instance_size,
        worker_report.ns_panel_instance_size
    );
    assert_eq!(worker_report.ns_panel_direct_ivars, 0);
    assert_eq!(worker_report.popup_menu_level, 101);
    assert!(worker_report.error.is_none());

    // 3. Repeated live AppKit panel self-test iterations on the real macOS main thread
    for iter in 0..5 {
        let report = run_panel_self_test()
            .unwrap_or_else(|e| panic!("main-thread panel self-test failed on iter {iter}: {e}"));

        assert!(
            report.objc_runtime_verified,
            "ObjC runtime ABI checks must pass"
        );
        assert!(
            report.live_appkit_verified,
            "live AppKit panel checks must run and pass on main thread"
        );
        if report.session_key_focus_available {
            assert!(
                report.key_window_acquired,
                "key-only panels must acquire key-window status when macOS session is unlocked/interactive"
            );
        }
        assert!(report.ns_window_instance_size > 0);
        assert_eq!(
            report.ns_window_instance_size, report.ns_panel_instance_size,
            "NSWindow and NSPanel must share identical instance size"
        );
        assert_eq!(
            report.ns_window_instance_size, report.key_only_panel_instance_size,
            "UniSyncKeyOnlyPanel must add zero ivar storage"
        );
        assert_eq!(
            report.ns_window_instance_size, report.passive_hud_panel_instance_size,
            "UniSyncPassiveHudPanel must add zero ivar storage"
        );
        assert!(
            report.mock_tao_window_instance_size > report.ns_window_instance_size,
            "mock TaoWindow subclass must carry custom ivars beyond NSWindow"
        );
        assert_eq!(report.ns_panel_direct_ivars, 0);
        assert_eq!(report.key_only_panel_direct_ivars, 0);
        assert_eq!(report.passive_hud_panel_direct_ivars, 0);
        assert_eq!(report.popup_menu_level, report.cg_popup_menu_level);
        assert_eq!(report.popup_menu_level, 101);
        assert_eq!(
            report.active_bridge_records_after, 0,
            "all bridged window records must be cleaned up on dealloc"
        );
        assert_eq!(
            report.mock_deinit_count, 4,
            "all 4 upgraded mock NSWindow subclass instances must run deinit"
        );
        assert_eq!(
            report.mock_field_deinit_count, 4,
            "all 4 custom ARC ivar boxes must be released without leaking"
        );
        assert!(
            report.mock_kvo_removed_count >= 2,
            "both pre-upgrade and post-upgrade KVO views (plus any styleMask rebuilds) must detach cleanly"
        );
        assert!(report.error.is_none());

        if iter == 0 {
            println!(
                "panel_main_thread_selftest PASS: NSWindow={}B, NSPanel={}B (ivars={}), \
                 KeyOnly={}B (ivars={}), PassiveHud={}B (ivars={}), MockTao={}B, \
                 level=.popUpMenu ({} == CG {}), key_focus_avail={}, key_acquired={}, \
                 deinits={}/{}, kvo_removed={}, leaked_records={}",
                report.ns_window_instance_size,
                report.ns_panel_instance_size,
                report.ns_panel_direct_ivars,
                report.key_only_panel_instance_size,
                report.key_only_panel_direct_ivars,
                report.passive_hud_panel_instance_size,
                report.passive_hud_panel_direct_ivars,
                report.mock_tao_window_instance_size,
                report.popup_menu_level,
                report.cg_popup_menu_level,
                report.session_key_focus_available,
                report.key_window_acquired,
                report.mock_deinit_count,
                report.mock_field_deinit_count,
                report.mock_kvo_removed_count,
                report.active_bridge_records_after,
            );
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {}
