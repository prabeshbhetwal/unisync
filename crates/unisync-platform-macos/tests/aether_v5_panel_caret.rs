#![cfg(target_os = "macos")]

use std::ptr;
use std::time::Instant;
use unisync_platform_macos::{
    appkit_rect_to_cg_logical, cg_point_to_appkit, clamp_rect_to_visible_frame,
    configure_key_only_panel, configure_non_activating_floating_panel, configure_passive_hud_panel,
    dismiss_panel, get_caret_or_cursor_rect, get_cursor_screen_pos, get_frontmost_app_info,
    is_accessibility_trusted, is_valid_caret_rect, make_window_non_activating,
    remember_frontmost_app, resolve_visible_frame_for_logical_point, run_panel_self_test,
    summon_key_only_panel, summon_passive_hud_panel, visible_frame_for_logical_point,
    AppKitScreenGeometry, CaretOrCursorRect, CaretRectSource, FrontmostAppInfo, LogicalRect,
    PanelSelfTestReport, PlatformError, CARET_WINDOW_BOUNDS_TOLERANCE, MAX_VALID_CARET_HEIGHT,
    MAX_VALID_CARET_WIDTH,
};

#[test]
fn panel_api_null_pointer_guards_reject_null_safely() {
    // Every unsafe panel configuration, summon, and dismiss API must reject null pointers
    // before touching AppKit or DispatchQueue.main (never deadlocking worker threads).
    unsafe {
        assert!(matches!(
            make_window_non_activating(ptr::null_mut()),
            Err(PlatformError::InvalidArgument(_))
        ));
        assert!(matches!(
            configure_non_activating_floating_panel(ptr::null_mut()),
            Err(PlatformError::InvalidArgument(_))
        ));
        assert!(matches!(
            configure_key_only_panel(ptr::null_mut()),
            Err(PlatformError::InvalidArgument(_))
        ));
        assert!(matches!(
            configure_passive_hud_panel(ptr::null_mut()),
            Err(PlatformError::InvalidArgument(_))
        ));
        assert!(matches!(
            summon_key_only_panel(ptr::null_mut()),
            Err(PlatformError::InvalidArgument(_))
        ));
        assert!(matches!(
            summon_passive_hud_panel(ptr::null_mut()),
            Err(PlatformError::InvalidArgument(_))
        ));
        assert!(matches!(
            dismiss_panel(ptr::null_mut()),
            Err(PlatformError::InvalidArgument(_))
        ));
    }
}

#[test]
fn panel_objc_runtime_self_test_verifies_abi_layout_and_level_without_deadlock() {
    let report = run_panel_self_test()
        .expect("ObjC runtime panel self-test must pass on worker thread without deadlock");

    assert!(report.objc_runtime_verified);
    assert!(!report.live_appkit_verified);
    assert!(!report.session_key_focus_available);
    assert!(!report.key_window_acquired);
    assert!(report.error.is_none());
    assert!(report.ns_window_instance_size > 0);
    assert_eq!(
        report.ns_window_instance_size, report.ns_panel_instance_size,
        "NSWindow and NSPanel must share identical instance size"
    );
    assert_eq!(
        report.ns_window_instance_size, report.key_only_panel_instance_size,
        "UniSyncKeyOnlyPanel must declare zero stored properties"
    );
    assert_eq!(
        report.ns_window_instance_size, report.passive_hud_panel_instance_size,
        "UniSyncPassiveHudPanel must declare zero stored properties"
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
    assert_eq!(report.active_bridge_records_after, 0);

    // Serde JSON roundtrip check
    let json = serde_json::to_string(&report).expect("serialize PanelSelfTestReport");
    let decoded: PanelSelfTestReport =
        serde_json::from_str(&json).expect("deserialize PanelSelfTestReport");
    assert_eq!(decoded, report);
}

#[test]
fn caret_validation_covers_degenerate_boundary_and_multimonitor_cases() {
    let win = Some(LogicalRect::new(100.0, 80.0, 900.0, 700.0));

    // Valid I-beam (zero width), normal selection, tiny height, and exact max bounds
    assert!(is_valid_caret_rect(
        LogicalRect::new(240.0, 320.0, 0.0, 18.0),
        win
    ));
    assert!(is_valid_caret_rect(
        LogicalRect::new(240.0, 320.0, 120.0, 0.5),
        win
    ));
    assert!(is_valid_caret_rect(
        LogicalRect::new(240.0, 320.0, MAX_VALID_CARET_WIDTH, MAX_VALID_CARET_HEIGHT),
        win
    ));

    // Exact tolerance boundary inside focused window vs just outside
    let tol = CARET_WINDOW_BOUNDS_TOLERANCE;
    assert!(is_valid_caret_rect(
        LogicalRect::new(100.0 - tol, 80.0 - tol, 1.0, 16.0),
        win
    ));
    assert!(is_valid_caret_rect(
        LogicalRect::new(1000.0 + tol, 780.0 + tol, 1.0, 16.0),
        win
    ));
    assert!(!is_valid_caret_rect(
        LogicalRect::new(100.0 - tol - 0.01, 200.0, 1.0, 16.0),
        win
    ));
    assert!(!is_valid_caret_rect(
        LogicalRect::new(1000.0 + tol + 0.01, 200.0, 1.0, 16.0),
        win
    ));
    assert!(!is_valid_caret_rect(
        LogicalRect::new(200.0, 80.0 - tol - 0.01, 1.0, 16.0),
        win
    ));
    assert!(!is_valid_caret_rect(
        LogicalRect::new(200.0, 780.0 + tol + 0.01, 1.0, 16.0),
        win
    ));

    // Degenerate (0, 0) origin rejected in every variant (even when window starts at (0, 0))
    let origin_win = Some(LogicalRect::new(0.0, 0.0, 1512.0, 982.0));
    assert!(!is_valid_caret_rect(
        LogicalRect::new(0.0, 0.0, 0.0, 0.0),
        None
    ));
    assert!(!is_valid_caret_rect(
        LogicalRect::new(0.0, 0.0, 1.0, 18.0),
        origin_win
    ));
    assert!(!is_valid_caret_rect(
        LogicalRect::new(-0.0, 0.0, 2.0, 16.0),
        origin_win
    ));
    assert!(!is_valid_caret_rect(
        LogicalRect::new(1e-7, -1e-7, 2.0, 16.0),
        origin_win
    ));
    // Non-zero on one axis IS allowed
    assert!(is_valid_caret_rect(
        LogicalRect::new(0.0, 42.0, 1.0, 18.0),
        origin_win
    ));
    assert!(is_valid_caret_rect(
        LogicalRect::new(42.0, 0.0, 1.0, 18.0),
        origin_win
    ));

    // Negative coordinates on secondary monitor above/left of primary
    let neg_win = Some(LogicalRect::new(-1920.0, -1440.0, 1600.0, 1000.0));
    assert!(is_valid_caret_rect(
        LogicalRect::new(-1200.0, -800.0, 1.0, 18.0),
        neg_win
    ));
    assert!(!is_valid_caret_rect(
        LogicalRect::new(100.0, 100.0, 1.0, 18.0),
        neg_win
    ));

    // Invalid heights and widths
    assert!(!is_valid_caret_rect(
        LogicalRect::new(240.0, 320.0, 1.0, 0.0),
        win
    ));
    assert!(!is_valid_caret_rect(
        LogicalRect::new(240.0, 320.0, 1.0, -0.01),
        win
    ));
    assert!(!is_valid_caret_rect(
        LogicalRect::new(240.0, 320.0, 1.0, MAX_VALID_CARET_HEIGHT + 0.01),
        win
    ));
    assert!(!is_valid_caret_rect(
        LogicalRect::new(240.0, 320.0, -0.01, 18.0),
        win
    ));
    assert!(!is_valid_caret_rect(
        LogicalRect::new(240.0, 320.0, MAX_VALID_CARET_WIDTH + 0.01, 18.0),
        win
    ));

    // Non-finite caret or window fields
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(!is_valid_caret_rect(
            LogicalRect::new(bad, 320.0, 1.0, 18.0),
            win
        ));
        assert!(!is_valid_caret_rect(
            LogicalRect::new(240.0, bad, 1.0, 18.0),
            win
        ));
        assert!(!is_valid_caret_rect(
            LogicalRect::new(240.0, 320.0, bad, 18.0),
            win
        ));
        assert!(!is_valid_caret_rect(
            LogicalRect::new(240.0, 320.0, 1.0, bad),
            win
        ));
        assert!(!is_valid_caret_rect(
            LogicalRect::new(240.0, 320.0, 1.0, 18.0),
            Some(LogicalRect::new(bad, 80.0, 900.0, 700.0))
        ));
    }

    // Invalid window dimensions
    assert!(!is_valid_caret_rect(
        LogicalRect::new(240.0, 320.0, 1.0, 18.0),
        Some(LogicalRect::new(100.0, 80.0, 0.0, 700.0))
    ));
    assert!(!is_valid_caret_rect(
        LogicalRect::new(240.0, 320.0, 1.0, 18.0),
        Some(LogicalRect::new(100.0, 80.0, 900.0, -10.0))
    ));

    // Without focused window bounds, valid off-origin rect passes
    assert!(is_valid_caret_rect(
        LogicalRect::new(400.0, 300.0, 2.0, 20.0),
        None
    ));
}

#[test]
fn caret_or_cursor_rect_returns_valid_geometry_and_fast_mouse_fallback() {
    let trusted = is_accessibility_trusted(false);
    let caret = get_caret_or_cursor_rect();
    assert!(
        caret.as_logical_rect().is_finite(),
        "caret/cursor rect must be finite: {caret:?}"
    );

    match caret.source {
        CaretRectSource::TextCaret => {
            assert!(
                trusted,
                "TextCaret must only be returned when AXIsProcessTrusted() is true"
            );
            assert!(
                is_valid_caret_rect(caret.as_logical_rect(), None),
                "live TextCaret must satisfy caret validation invariants: {caret:?}"
            );
        }
        CaretRectSource::MousePointer => {
            assert_eq!(caret.width, 0.0);
            assert_eq!(caret.height, 0.0);
            let (cx, cy) = get_cursor_screen_pos();
            assert!(cx.is_finite() && cy.is_finite());
        }
    }

    // Measure fallback latency when Accessibility is not trusted (must be sub-millisecond).
    if !trusted {
        let iters = 200u32;
        let start = Instant::now();
        for _ in 0..iters {
            let c = get_caret_or_cursor_rect();
            assert_eq!(c.source, CaretRectSource::MousePointer);
            assert!(c.as_logical_rect().is_finite());
        }
        let elapsed = start.elapsed();
        let avg_us = elapsed.as_secs_f64() * 1_000_000.0 / f64::from(iters);
        assert!(
            avg_us < 1000.0,
            "untrusted mouse-pointer fallback must be fast (<1ms avg under load), got {avg_us:.2}us"
        );
    }

    // Serde roundtrip check
    let json = serde_json::to_string(&caret).expect("serialize CaretOrCursorRect");
    let decoded: CaretOrCursorRect =
        serde_json::from_str(&json).expect("deserialize CaretOrCursorRect");
    assert_eq!(decoded, caret);
}

#[test]
fn frontmost_app_info_never_attributes_self_and_matches_non_prompting_ax_trust() {
    let trusted = is_accessibility_trusted(false);
    let _remembered = remember_frontmost_app();

    let info = get_frontmost_app_info().expect("get_frontmost_app_info must succeed");
    assert_eq!(
        info.ax_trusted, trusted,
        "FrontmostAppInfo.ax_trusted must match non-prompting is_accessibility_trusted(false)"
    );
    assert_ne!(
        info.bundle_id.as_deref(),
        Some(""),
        "empty bundle_id must be normalized to None"
    );
    assert_ne!(
        info.localized_name.as_deref(),
        Some(""),
        "empty localized_name must be normalized to None"
    );
    if let Some(name) = info.localized_name.as_deref() {
        assert!(
            !name.contains("aether_v5_panel_caret"),
            "frontmost app info must never attribute to our own test process: {info:?}"
        );
    }

    // Serde deserialization handles omitted optional fields (Swift JSONEncoder omits nil keys)
    let minimal: FrontmostAppInfo =
        serde_json::from_str(r#"{"ax_trusted":false}"#).expect("decode minimal FrontmostAppInfo");
    assert_eq!(
        minimal,
        FrontmostAppInfo {
            bundle_id: None,
            localized_name: None,
            ax_trusted: false,
        }
    );

    let roundtrip: FrontmostAppInfo =
        serde_json::from_str(&serde_json::to_string(&info).expect("encode FrontmostAppInfo"))
            .expect("decode FrontmostAppInfo");
    assert_eq!(roundtrip, info);
}

#[test]
fn multimonitor_retina_2x_plus_1x_coordinate_conversion_and_clamping() {
    // 5-monitor topology mixing Retina 2x primary + four 1x external monitors in all directions:
    // - Primary (index 2 — deliberately NOT index 0!): 1512x982, 37pt notch top, 70pt Dock bottom
    // - Right: 1920x1080 top-aligned (AppKit y = -98), 25pt menu bar
    // - Above: 2560x1440 centered above primary (AppKit y = 982), 25pt menu bar
    // - Left:  1920x1080 bottom-aligned (AppKit y = 0), 60pt left Dock, 25pt menu bar
    // - Below: 1920x1080 centered below primary (AppKit y = -1080), 25pt menu bar, 50pt bottom Dock
    let screens = vec![
        AppKitScreenGeometry {
            frame: LogicalRect::new(1512.0, -98.0, 1920.0, 1080.0),
            visible_frame: LogicalRect::new(1512.0, -98.0, 1920.0, 1055.0),
        },
        AppKitScreenGeometry {
            frame: LogicalRect::new(-524.0, 982.0, 2560.0, 1440.0),
            visible_frame: LogicalRect::new(-524.0, 982.0, 2560.0, 1415.0),
        },
        AppKitScreenGeometry {
            frame: LogicalRect::new(0.0, 0.0, 1512.0, 982.0),
            visible_frame: LogicalRect::new(0.0, 70.0, 1512.0, 875.0),
        },
        AppKitScreenGeometry {
            frame: LogicalRect::new(-1920.0, 0.0, 1920.0, 1080.0),
            visible_frame: LogicalRect::new(-1860.0, 0.0, 1860.0, 1055.0),
        },
        AppKitScreenGeometry {
            frame: LogicalRect::new(-204.0, -1080.0, 1920.0, 1080.0),
            visible_frame: LogicalRect::new(-204.0, -1030.0, 1920.0, 1005.0),
        },
    ];

    let primary_vis = LogicalRect::new(0.0, 37.0, 1512.0, 875.0);
    let right_vis = LogicalRect::new(1512.0, 25.0, 1920.0, 1055.0);
    let upper_vis = LogicalRect::new(-524.0, -1415.0, 2560.0, 1415.0);
    let left_vis = LogicalRect::new(-1860.0, -73.0, 1860.0, 1055.0);
    let lower_vis = LogicalRect::new(-204.0, 1007.0, 1920.0, 1005.0);

    // Direct formula checks (cgY = primaryHeight - frame.maxY)
    assert_eq!(
        appkit_rect_to_cg_logical(screens[2].visible_frame, 982.0),
        primary_vis
    );
    assert_eq!(
        appkit_rect_to_cg_logical(screens[0].visible_frame, 982.0),
        right_vis
    );
    assert_eq!(
        appkit_rect_to_cg_logical(screens[1].visible_frame, 982.0),
        upper_vis
    );
    assert_eq!(
        appkit_rect_to_cg_logical(screens[3].visible_frame, 982.0),
        left_vis
    );
    assert_eq!(
        appkit_rect_to_cg_logical(screens[4].visible_frame, 982.0),
        lower_vis
    );
    assert_eq!(cg_point_to_appkit(1512.0, 0.0, 982.0), (1512.0, 982.0));
    assert_eq!(cg_point_to_appkit(-204.0, 2062.0, 982.0), (-204.0, -1080.0));

    // Seam and interior containment across all 5 monitors
    assert_eq!(
        resolve_visible_frame_for_logical_point(0.0, 0.0, &screens),
        Some(primary_vis)
    );
    assert_eq!(
        resolve_visible_frame_for_logical_point(750.0, 500.0, &screens),
        Some(primary_vis)
    );
    assert_eq!(
        resolve_visible_frame_for_logical_point(1512.0, 0.0, &screens),
        Some(right_vis)
    );
    assert_eq!(
        resolve_visible_frame_for_logical_point(3432.0, 1080.0, &screens),
        Some(right_vis)
    );
    assert_eq!(
        resolve_visible_frame_for_logical_point(500.0, -1.0, &screens),
        Some(upper_vis)
    );
    assert_eq!(
        resolve_visible_frame_for_logical_point(-1.0, 400.0, &screens),
        Some(left_vis)
    );
    assert_eq!(
        resolve_visible_frame_for_logical_point(400.0, 982.0, &screens),
        Some(lower_vis)
    );
    assert_eq!(
        resolve_visible_frame_for_logical_point(400.0, 2062.0, &screens),
        Some(lower_vis)
    );

    // Nearest-screen fallback for off-screen points
    assert_eq!(
        resolve_visible_frame_for_logical_point(9000.0, 500.0, &screens),
        Some(right_vis)
    );
    assert_eq!(
        resolve_visible_frame_for_logical_point(-9000.0, 500.0, &screens),
        Some(left_vis)
    );
    assert_eq!(
        resolve_visible_frame_for_logical_point(500.0, -5000.0, &screens),
        Some(upper_vis)
    );
    assert_eq!(
        resolve_visible_frame_for_logical_point(500.0, 5000.0, &screens),
        Some(lower_vis)
    );

    // Invalid inputs
    assert_eq!(
        resolve_visible_frame_for_logical_point(f64::NAN, 10.0, &screens),
        None
    );
    assert_eq!(
        resolve_visible_frame_for_logical_point(10.0, f64::NEG_INFINITY, &screens),
        None
    );
    assert_eq!(resolve_visible_frame_for_logical_point(10.0, 10.0, &[]), None);

    // Clamping edge cases: margins, negative monitor coords, huge margin, invalid inputs, oversized rect
    assert_eq!(
        clamp_rect_to_visible_frame(LogicalRect::new(1450.0, 900.0, 360.0, 420.0), primary_vis, 12.0),
        LogicalRect::new(1140.0, 480.0, 360.0, 420.0)
    );
    assert_eq!(
        clamp_rect_to_visible_frame(LogicalRect::new(-1900.0, -200.0, 360.0, 420.0), left_vis, 10.0),
        LogicalRect::new(-1850.0, -63.0, 360.0, 420.0)
    );
    assert_eq!(
        clamp_rect_to_visible_frame(LogicalRect::new(0.0, 0.0, 360.0, 420.0), primary_vis, -10.0),
        LogicalRect::new(0.0, 37.0, 360.0, 420.0)
    );
    assert_eq!(
        clamp_rect_to_visible_frame(LogicalRect::new(0.0, 0.0, 360.0, 420.0), primary_vis, f64::NAN),
        LogicalRect::new(0.0, 37.0, 360.0, 420.0)
    );
    // Margin larger than half visible frame never panics and collapses cleanly to center point
    let collapsed = clamp_rect_to_visible_frame(
        LogicalRect::new(100.0, 100.0, 300.0, 200.0),
        LogicalRect::new(10.0, 20.0, 100.0, 80.0),
        999.0,
    );
    assert_eq!(collapsed, LogicalRect::new(60.0, 60.0, 0.0, 0.0));
    // Non-finite desired coords clamp safely to inset origin
    let sanitized = clamp_rect_to_visible_frame(
        LogicalRect::new(f64::NAN, f64::INFINITY, -5.0, f64::NAN),
        primary_vis,
        8.0,
    );
    assert_eq!(sanitized, LogicalRect::new(8.0, 45.0, 0.0, 0.0));
    // Invalid visible frame yields zero rect
    assert_eq!(
        clamp_rect_to_visible_frame(
            LogicalRect::new(10.0, 10.0, 100.0, 100.0),
            LogicalRect::new(0.0, 0.0, 0.0, 100.0),
            8.0
        ),
        LogicalRect::new(0.0, 0.0, 0.0, 0.0)
    );
}

#[test]
fn live_visible_frame_for_logical_point_handles_cursor_offscreen_and_non_finite() {
    assert_eq!(visible_frame_for_logical_point(f64::NAN, 0.0), None);
    assert_eq!(visible_frame_for_logical_point(0.0, f64::INFINITY), None);
    assert_eq!(visible_frame_for_logical_point(f64::NEG_INFINITY, 0.0), None);

    let caret = get_caret_or_cursor_rect();
    if let Some(frame) = visible_frame_for_logical_point(caret.x, caret.y) {
        assert!(frame.is_finite());
        assert!(frame.width > 0.0 && frame.height > 0.0);

        let popup = clamp_rect_to_visible_frame(
            LogicalRect::new(caret.x, caret.y + caret.height + 6.0, 380.0, 440.0),
            frame,
            12.0,
        );
        assert!(popup.is_finite());
        assert!(popup.x >= frame.x);
        assert!(popup.y >= frame.y);
        assert!(popup.max_x() <= frame.max_x() + 1e-6);
        assert!(popup.max_y() <= frame.max_y() + 1e-6);
    }

    // Off-screen extreme coordinates must cleanly fall back to nearest display without crashing
    for (ox, oy) in [(50_000.0, 50_000.0), (-50_000.0, -50_000.0)] {
        if let Some(frame) = visible_frame_for_logical_point(ox, oy) {
            assert!(frame.is_finite());
            assert!(frame.width > 0.0 && frame.height > 0.0);
        }
    }
}

#[test]
fn concurrent_ffi_stress_loop_zero_crashes_or_leaks() {
    let expected_trusted = is_accessibility_trusted(false);
    let start = Instant::now();

    let handles: Vec<_> = (0..4)
        .map(|_| {
            std::thread::spawn(move || {
                for i in 0..100 {
                    let caret = get_caret_or_cursor_rect();
                    assert!(caret.as_logical_rect().is_finite());

                    let info = get_frontmost_app_info()
                        .expect("get_frontmost_app_info stress iteration must succeed");
                    assert_eq!(info.ax_trusted, expected_trusted);

                    if let Some(vis) = visible_frame_for_logical_point(caret.x, caret.y) {
                        assert!(vis.is_finite() && vis.width > 0.0 && vis.height > 0.0);
                    }

                    if i % 10 == 0 {
                        let report =
                            run_panel_self_test().expect("panel self-test stress iteration");
                        assert!(report.objc_runtime_verified);
                        assert_eq!(report.popup_menu_level, 101);
                        assert!(report.error.is_none());
                    }
                }
            })
        })
        .collect();

    for h in handles {
        h.join().expect("stress worker thread must not panic");
    }

    let elapsed = start.elapsed();
    assert!(
        elapsed.as_secs() < 15,
        "400 concurrent FFI iterations across 4 threads should finish promptly, took {elapsed:?}"
    );
}
