//! Integration tests for Windows background survival hardening:
//! - EcoQoS / `ProcessPowerThrottling` opt-out public API & live execution
//! - Safe notification listener status probing
//! - Non-activating window helper validation

use unisync_platform_windows::{
    disable_process_power_throttling, notification_access_status,
    restore_default_process_power_throttling, NotificationAccessStatus, PowerThrottlingReport,
    PowerThrottlingStatus, ProcessPowerThrottlingGuard, POWER_THROTTLING_CURRENT_VERSION,
    POWER_THROTTLING_EXECUTION_SPEED, POWER_THROTTLING_OPT_OUT_STATE_MASK,
};

#[test]
fn power_throttling_public_api_constants_and_live_execution() {
    assert_eq!(POWER_THROTTLING_CURRENT_VERSION, 1);
    assert_eq!(POWER_THROTTLING_EXECUTION_SPEED, 1);
    assert_eq!(POWER_THROTTLING_OPT_OUT_STATE_MASK, 0);

    let report: PowerThrottlingReport = disable_process_power_throttling();
    assert!(!report.detail.is_empty());

    #[cfg(windows)]
    {
        assert!(
            matches!(
                report.status,
                PowerThrottlingStatus::Disabled | PowerThrottlingStatus::Unsupported
            ),
            "unexpected Windows power throttling result: {report:?}"
        );
        if report.is_disabled() {
            assert_eq!(report.win32_error, None);
            let guard = ProcessPowerThrottlingGuard::opt_out();
            assert!(guard.report().is_disabled());
            drop(guard);

            // Re-enable opt-out and restore cleanly to verify idempotency.
            assert!(disable_process_power_throttling().is_disabled());
            let restored = restore_default_process_power_throttling();
            assert_eq!(restored.status, PowerThrottlingStatus::SystemDefault);
        }
    }

    #[cfg(not(windows))]
    {
        assert_eq!(report.status, PowerThrottlingStatus::Unsupported);
        assert_eq!(report.win32_error, None);
        assert!(!report.is_disabled());
        let guard = ProcessPowerThrottlingGuard::opt_out();
        assert_eq!(guard.report().status, PowerThrottlingStatus::Unsupported);
        assert_eq!(guard.report().win32_error, None);
        assert!(!guard.report().is_disabled());
        drop(guard);
        let restored = restore_default_process_power_throttling();
        assert_eq!(restored.status, PowerThrottlingStatus::Unsupported);
    }
}

#[test]
fn notification_access_probe_is_non_fatal() {
    let report = notification_access_status();
    assert!(!report.detail.is_empty());
    assert!(matches!(
        report.access,
        NotificationAccessStatus::Allowed
            | NotificationAccessStatus::Denied
            | NotificationAccessStatus::Unspecified
            | NotificationAccessStatus::Unavailable
    ));
}

#[cfg(windows)]
#[test]
fn make_hwnd_non_activating_rejects_invalid_hwnds_cleanly() {
    use unisync_platform_windows::{make_hwnd_non_activating, PlatformError};

    for bad in [0isize, -1isize, 0x1337isize] {
        assert!(matches!(
            make_hwnd_non_activating(bad),
            Err(PlatformError::Win32 {
                api: "IsWindow",
                ..
            })
        ));
    }
}
