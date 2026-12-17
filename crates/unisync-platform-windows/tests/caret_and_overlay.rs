//! Dedicated QA torture integration tests for `unisync-platform-windows` 3-tier caret/cursor
//! resolution, DWM instant-overlay configuration, and foreground application metadata.

#[cfg(windows)]
use std::time::Duration;
use unisync_platform_windows::is_valid_caret_rect;
#[cfg(windows)]
use unisync_platform_windows::{
    configure_instant_overlay_window, disable_dwm_transitions_and_round, get_app_info_for_hwnd,
    get_caret_or_cursor_rect, get_caret_screen_rect, get_foreground_app_info,
    normalize_process_display_name, CaretAnchorSource, ForegroundAppInfo, PlatformError,
    WindowsAnchorRect, DEFAULT_CARET_TIMEOUT,
};

#[test]
fn caret_rect_validation_torture_matrix() {
    // Degenerate (0, 0) must ALWAYS be rejected regardless of size or scale.
    assert!(!is_valid_caret_rect(0, 0, 1, 18, 1.0, None));
    assert!(!is_valid_caret_rect(0, 0, 2, 24, 1.75, Some((-100, -100, 500, 500))));

    // Negative width or non-positive height rejected.
    assert!(!is_valid_caret_rect(120, 240, -1, 20, 1.0, None));
    assert!(!is_valid_caret_rect(120, 240, 2, 0, 1.0, None));
    assert!(!is_valid_caret_rect(120, 240, 2, -20, 1.5, None));

    // > 200 * scale.max(1.0) rejected across 100%, 125%, 150%, 175%, 200% DPI + degenerate scales.
    for (scale, expected_max) in [
        (0.5, 200),
        (1.0, 200),
        (1.25, 250),
        (1.5, 300),
        (1.75, 350),
        (2.0, 400),
        (f64::NAN, 200),
        (f64::INFINITY, 200),
        (f64::NEG_INFINITY, 200),
    ] {
        assert!(
            is_valid_caret_rect(320, 180, 2, expected_max, scale, None),
            "expected height={expected_max} valid at scale={scale}"
        );
        assert!(
            !is_valid_caret_rect(320, 180, 2, expected_max + 1, scale, None),
            "expected height={} rejected at scale={scale}",
            expected_max + 1
        );
    }

    // Negative multi-monitor bounds + extreme i32 coordinates must never overflow.
    let neg_bounds = Some((-1920, -1080, 0, 0));
    assert!(is_valid_caret_rect(-1900, -500, 0, 20, 1.0, neg_bounds));
    assert!(!is_valid_caret_rect(-1921, -500, 0, 20, 1.0, neg_bounds));
    assert!(!is_valid_caret_rect(1, -500, 0, 20, 1.0, neg_bounds));
    assert!(!is_valid_caret_rect(-500, -1105, 2, 20, 1.0, neg_bounds));
    assert!(!is_valid_caret_rect(-500, 0, 2, 20, 1.0, neg_bounds));
    assert!(is_valid_caret_rect(i32::MAX - 5, 100, 2, 20, 1.0, None));
}

#[cfg(windows)]
#[test]
fn normalize_process_display_name_handles_known_paths_quotes_and_multibyte_utf8() {
    assert_eq!(
        normalize_process_display_name(r"C:\Program Files\Microsoft VS Code\Code.exe"),
        "VS Code"
    );
    assert_eq!(
        normalize_process_display_name(r"C:\Program Files\Microsoft VS Code Insiders\Code - Insiders.exe"),
        "VS Code Insiders"
    );
    assert_eq!(
        normalize_process_display_name(r#""C:\Program Files (x86)\Microsoft\Edge\Application\msedge.EXE""#),
        "Edge"
    );
    assert_eq!(normalize_process_display_name("wt.exe"), "Windows Terminal");
    assert_eq!(normalize_process_display_name("1Password.exe"), "1Password");
    assert_eq!(normalize_process_display_name("Bitwarden.exe"), "Bitwarden");
    assert_eq!(normalize_process_display_name("KeePassXC.exe"), "KeePassXC");
    assert_eq!(normalize_process_display_name("slack.exe"), "Slack");
    assert_eq!(normalize_process_display_name("figma.exe"), "Figma");
    assert_eq!(normalize_process_display_name("custom_tool-v2.exe"), "Custom Tool V2");
    assert_eq!(normalize_process_display_name(""), "");
    assert_eq!(normalize_process_display_name(r"C:\Dir\.exe"), "");

    // Non-ASCII multi-byte UTF-8 names where `len - 4` is not a char boundary must never panic.
    assert_eq!(normalize_process_display_name("日本語"), "日本語");
    assert_eq!(normalize_process_display_name("アプリ"), "アプリ");
    assert_eq!(normalize_process_display_name(r"C:\Apps\日本語.EXE"), "日本語");
    assert_eq!(normalize_process_display_name("ééa"), "Ééa");
    assert_eq!(normalize_process_display_name("café.exe"), "Café");
}

#[cfg(windows)]
#[test]
fn invalid_hwnd_rejected_by_overlay_dwm_and_app_info() {
    for bad in [0isize, -1isize, 0x1234isize, isize::MIN] {
        assert!(matches!(
            configure_instant_overlay_window(bad),
            Err(PlatformError::Win32 { api: "IsWindow", .. })
        ));
        assert!(matches!(
            disable_dwm_transitions_and_round(bad),
            Err(PlatformError::Win32 { api: "IsWindow", .. })
        ));
        assert!(get_app_info_for_hwnd(bad).is_none());
    }
}

#[cfg(windows)]
#[test]
fn live_locked_desktop_safe_caret_cursor_and_foreground_probes() {
    assert_eq!(DEFAULT_CARET_TIMEOUT, Duration::from_millis(12));

    // Zero timeout bypasses Tier 1 UIA cleanly.
    let _ = get_caret_screen_rect(Duration::ZERO);
    // Standard bounded timeout must return quickly and never panic.
    if let Some(rect) = get_caret_screen_rect(DEFAULT_CARET_TIMEOUT) {
        let _: WindowsAnchorRect = rect;
        assert!(matches!(
            rect.source,
            CaretAnchorSource::UiAutomation | CaretAnchorSource::Win32Caret
        ));
        assert!(rect.height > 0);
        assert!(rect.width >= 0);
    }

    match get_caret_or_cursor_rect() {
        Ok(anchor) => {
            assert!(anchor.height > 0);
            assert!(anchor.width >= 0);
        }
        // ERROR_ACCESS_DENIED (5) is expected when desktop is locked / non-interactive.
        Err(PlatformError::Win32 { code: 5, .. }) => {}
        Err(err) => panic!("unexpected get_caret_or_cursor_rect error: {err}"),
    }

    if let Some(app) = get_foreground_app_info() {
        let _: ForegroundAppInfo = app.clone();
        assert_ne!(app.hwnd, 0);
    }
}
