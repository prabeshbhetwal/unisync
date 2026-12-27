//! Windows EcoQoS / Efficiency Mode (`ProcessPowerThrottling`) opt-out helpers.
//!
//! Windows 10 (1709+) and Windows 11 can place tray/background processes into EcoQoS /
//! Efficiency Mode (`PROCESS_POWER_THROTTLING_EXECUTION_SPEED`) when all visible windows are
//! hidden or under heavy system load, throttling timers, network I/O, and background sync work.
//!
//! Calling [`disable_process_power_throttling`] invokes:
//! `SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, ...)` with:
//! - `Version = PROCESS_POWER_THROTTLING_CURRENT_VERSION` (`1`)
//! - `ControlMask = PROCESS_POWER_THROTTLING_EXECUTION_SPEED` (`1`)
//! - `StateMask = 0` (explicitly disables EcoQoS execution-speed throttling)
//!
//! All helpers are strictly non-fatal: unsupported Windows builds, `ERROR_INVALID_PARAMETER`,
//! `ERROR_ACCESS_DENIED`, and non-Windows targets return a structured [`PowerThrottlingReport`]
//! and log clearly without ever panicking or crashing startup.

use serde::{Deserialize, Serialize};
#[cfg(windows)]
use tracing::{debug, info, warn};

/// Matches Win32 `PROCESS_POWER_THROTTLING_CURRENT_VERSION` (`1`).
pub const POWER_THROTTLING_CURRENT_VERSION: u32 = 1;
/// Matches Win32 `PROCESS_POWER_THROTTLING_EXECUTION_SPEED` (`0x1`).
pub const POWER_THROTTLING_EXECUTION_SPEED: u32 = 1;
/// `StateMask = 0` explicitly opts out of EcoQoS execution-speed throttling when paired with
/// `ControlMask = POWER_THROTTLING_EXECUTION_SPEED`.
pub const POWER_THROTTLING_OPT_OUT_STATE_MASK: u32 = 0;

/// Structured outcome of applying Windows `ProcessPowerThrottling` policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerThrottlingStatus {
    /// EcoQoS / Efficiency Mode execution-speed throttling is disabled for the current process.
    Disabled,
    /// Process power throttling was restored to OS-managed defaults (`ControlMask = 0`).
    SystemDefault,
    /// Current OS build or platform does not support `ProcessPowerThrottling` (non-fatal).
    Unsupported,
    /// OS denied modifying power throttling policy (`ERROR_ACCESS_DENIED`, non-fatal).
    AccessDenied,
    /// Another non-fatal Win32 error occurred.
    Failed,
}

impl PowerThrottlingStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::SystemDefault => "system_default",
            Self::Unsupported => "unsupported",
            Self::AccessDenied => "access_denied",
            Self::Failed => "failed",
        }
    }
}

/// Diagnostic report returned by [`disable_process_power_throttling`] and
/// [`restore_default_process_power_throttling`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowerThrottlingReport {
    pub status: PowerThrottlingStatus,
    pub win32_error: Option<u32>,
    pub detail: String,
}

impl PowerThrottlingReport {
    /// Returns `true` when EcoQoS execution-speed throttling was confirmed disabled.
    pub fn is_disabled(&self) -> bool {
        self.status == PowerThrottlingStatus::Disabled
    }
}

/// Classifies a Win32 error code from `SetProcessInformation(ProcessPowerThrottling)` into a
/// non-fatal structured [`PowerThrottlingReport`].
#[cfg(any(windows, test))]
pub(crate) fn classify_power_throttling_error(
    win32_error: u32,
    action: &str,
) -> PowerThrottlingReport {
    // Win32 error constants (kept numeric so cross-platform unit tests compile everywhere):
    // 5 = ERROR_ACCESS_DENIED
    // 50 = ERROR_NOT_SUPPORTED
    // 87 = ERROR_INVALID_PARAMETER (returned by older Windows builds without ProcessPowerThrottling)
    // 120 = ERROR_CALL_NOT_IMPLEMENTED
    // 127 = ERROR_PROC_NOT_FOUND
    match win32_error {
        50 | 87 | 120 | 127 => PowerThrottlingReport {
            status: PowerThrottlingStatus::Unsupported,
            win32_error: Some(win32_error),
            detail: format!(
                "Windows ProcessPowerThrottling ({action}) is unsupported on this OS build (code={win32_error}); continuing normally."
            ),
        },
        5 => PowerThrottlingReport {
            status: PowerThrottlingStatus::AccessDenied,
            win32_error: Some(win32_error),
            detail: format!(
                "Windows denied ProcessPowerThrottling ({action}) (ERROR_ACCESS_DENIED, code={win32_error}); continuing normally."
            ),
        },
        other => PowerThrottlingReport {
            status: PowerThrottlingStatus::Failed,
            win32_error: Some(other),
            detail: format!(
                "SetProcessInformation(ProcessPowerThrottling) failed during {action} (code={other}); continuing normally."
            ),
        },
    }
}

#[cfg(windows)]
mod win_impl {
    use super::*;
    use std::ffi::c_void;
    use std::mem::size_of;
    use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, ProcessPowerThrottling, SetProcessInformation,
        PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        PROCESS_POWER_THROTTLING_STATE,
    };

    /// Builds the Win32 `PROCESS_POWER_THROTTLING_STATE` opting out of EcoQoS execution-speed
    /// throttling (`ControlMask = EXECUTION_SPEED`, `StateMask = 0`).
    pub(crate) fn eco_qos_opt_out_state() -> PROCESS_POWER_THROTTLING_STATE {
        PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: POWER_THROTTLING_OPT_OUT_STATE_MASK,
        }
    }

    /// Builds the Win32 `PROCESS_POWER_THROTTLING_STATE` restoring OS-managed defaults
    /// (`ControlMask = 0`, `StateMask = 0`).
    pub(crate) fn eco_qos_default_state() -> PROCESS_POWER_THROTTLING_STATE {
        PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: 0,
            StateMask: 0,
        }
    }

    fn apply_power_throttling_state(
        state: PROCESS_POWER_THROTTLING_STATE,
        success_status: PowerThrottlingStatus,
        action: &str,
        success_detail: &'static str,
    ) -> PowerThrottlingReport {
        unsafe {
            SetLastError(0);
        }
        let ok = unsafe {
            SetProcessInformation(
                GetCurrentProcess(),
                ProcessPowerThrottling,
                &state as *const PROCESS_POWER_THROTTLING_STATE as *const c_void,
                size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            )
        };
        if ok != 0 {
            let report = PowerThrottlingReport {
                status: success_status,
                win32_error: None,
                detail: success_detail.into(),
            };
            info!(
                status = report.status.as_str(),
                control_mask = state.ControlMask,
                state_mask = state.StateMask,
                "{}",
                report.detail
            );
            return report;
        }

        let err = unsafe { GetLastError() };
        let report = classify_power_throttling_error(err, action);
        match report.status {
            PowerThrottlingStatus::Unsupported => {
                debug!(
                    status = report.status.as_str(),
                    win32_error = err,
                    "{}",
                    report.detail
                );
            }
            _ => {
                warn!(
                    status = report.status.as_str(),
                    win32_error = err,
                    "{}",
                    report.detail
                );
            }
        }
        report
    }

    pub(crate) fn disable_impl() -> PowerThrottlingReport {
        apply_power_throttling_state(
            eco_qos_opt_out_state(),
            PowerThrottlingStatus::Disabled,
            "opt_out_execution_speed",
            "Disabled Windows EcoQoS / Efficiency Mode execution-speed throttling for UniSync.",
        )
    }

    pub(crate) fn restore_default_impl() -> PowerThrottlingReport {
        apply_power_throttling_state(
            eco_qos_default_state(),
            PowerThrottlingStatus::SystemDefault,
            "restore_system_default",
            "Restored Windows ProcessPowerThrottling policy to OS-managed defaults.",
        )
    }
}

/// Opts the current Windows process out of EcoQoS / Efficiency Mode execution-speed throttling
/// (`PROCESS_POWER_THROTTLING_EXECUTION_SPEED`) so background sync, clipboard monitoring, OTP
/// arrivals, and transfers continue at full responsiveness when hidden to tray.
///
/// Strictly non-fatal and safe to call at desktop startup on any Windows version.
pub fn disable_process_power_throttling() -> PowerThrottlingReport {
    #[cfg(windows)]
    {
        win_impl::disable_impl()
    }
    #[cfg(not(windows))]
    {
        PowerThrottlingReport {
            status: PowerThrottlingStatus::Unsupported,
            win32_error: None,
            detail: "Windows ProcessPowerThrottling is only available on Windows.".into(),
        }
    }
}

/// Restores the current Windows process back to OS-managed power throttling defaults
/// (`ControlMask = 0, StateMask = 0`). Strictly non-fatal.
pub fn restore_default_process_power_throttling() -> PowerThrottlingReport {
    #[cfg(windows)]
    {
        win_impl::restore_default_impl()
    }
    #[cfg(not(windows))]
    {
        PowerThrottlingReport {
            status: PowerThrottlingStatus::Unsupported,
            win32_error: None,
            detail: "Windows ProcessPowerThrottling is only available on Windows.".into(),
        }
    }
}

/// Optional RAII guard that disables Windows EcoQoS execution-speed throttling on creation and
/// restores OS-managed defaults on [`Drop`] (if opt-out succeeded).
#[derive(Debug)]
pub struct ProcessPowerThrottlingGuard {
    report: PowerThrottlingReport,
}

impl ProcessPowerThrottlingGuard {
    /// Applies [`disable_process_power_throttling`] and wraps the resulting report in a guard.
    pub fn opt_out() -> Self {
        Self {
            report: disable_process_power_throttling(),
        }
    }

    /// Returns the diagnostic report produced when opting out of EcoQoS.
    pub fn report(&self) -> &PowerThrottlingReport {
        &self.report
    }
}

impl Drop for ProcessPowerThrottlingGuard {
    fn drop(&mut self) {
        if self.report.is_disabled() {
            let _ = restore_default_process_power_throttling();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_classification_maps_unsupported_access_denied_and_other_codes_cleanly() {
        for unsupported_code in [50u32, 87, 120, 127] {
            let report = classify_power_throttling_error(unsupported_code, "test");
            assert_eq!(report.status, PowerThrottlingStatus::Unsupported);
            assert_eq!(report.win32_error, Some(unsupported_code));
            assert!(!report.is_disabled());
            assert!(!report.detail.is_empty());
        }

        let denied = classify_power_throttling_error(5, "test");
        assert_eq!(denied.status, PowerThrottlingStatus::AccessDenied);
        assert_eq!(denied.win32_error, Some(5));
        assert!(!denied.is_disabled());

        let other = classify_power_throttling_error(1359, "test");
        assert_eq!(other.status, PowerThrottlingStatus::Failed);
        assert_eq!(other.win32_error, Some(1359));
        assert!(!other.is_disabled());
    }

    #[test]
    fn status_labels_and_constants_match_win32_spec() {
        assert_eq!(POWER_THROTTLING_CURRENT_VERSION, 1);
        assert_eq!(POWER_THROTTLING_EXECUTION_SPEED, 1);
        assert_eq!(POWER_THROTTLING_OPT_OUT_STATE_MASK, 0);
        assert_eq!(
            POWER_THROTTLING_EXECUTION_SPEED & POWER_THROTTLING_OPT_OUT_STATE_MASK,
            0
        );

        assert_eq!(PowerThrottlingStatus::Disabled.as_str(), "disabled");
        assert_eq!(
            PowerThrottlingStatus::SystemDefault.as_str(),
            "system_default"
        );
        assert_eq!(PowerThrottlingStatus::Unsupported.as_str(), "unsupported");
        assert_eq!(PowerThrottlingStatus::AccessDenied.as_str(), "access_denied");
        assert_eq!(PowerThrottlingStatus::Failed.as_str(), "failed");
    }

    #[cfg(windows)]
    #[test]
    fn win32_power_throttling_struct_layout_and_flags_match_abi_invariants() {
        use std::mem::{align_of, size_of};
        use windows_sys::Win32::Foundation::{
            ERROR_ACCESS_DENIED, ERROR_CALL_NOT_IMPLEMENTED, ERROR_INVALID_PARAMETER,
            ERROR_NOT_SUPPORTED, ERROR_PROC_NOT_FOUND,
        };
        use windows_sys::Win32::System::Threading::{
            ProcessPowerThrottling, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
        };

        assert_eq!(size_of::<PROCESS_POWER_THROTTLING_STATE>(), 12);
        assert_eq!(align_of::<PROCESS_POWER_THROTTLING_STATE>(), 4);
        assert_eq!(ProcessPowerThrottling, 4);
        assert_eq!(
            PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            POWER_THROTTLING_CURRENT_VERSION
        );
        assert_eq!(
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            POWER_THROTTLING_EXECUTION_SPEED
        );

        // Verify numeric error codes in classify_power_throttling_error match windows-sys.
        assert_eq!(ERROR_ACCESS_DENIED, 5);
        assert_eq!(ERROR_NOT_SUPPORTED, 50);
        assert_eq!(ERROR_INVALID_PARAMETER, 87);
        assert_eq!(ERROR_CALL_NOT_IMPLEMENTED, 120);
        assert_eq!(ERROR_PROC_NOT_FOUND, 127);

        let opt_out = win_impl::eco_qos_opt_out_state();
        assert_eq!(opt_out.Version, PROCESS_POWER_THROTTLING_CURRENT_VERSION);
        assert_eq!(
            opt_out.ControlMask,
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED
        );
        assert_eq!(opt_out.StateMask, 0);
        assert_eq!(
            opt_out.ControlMask & opt_out.StateMask,
            0,
            "StateMask bit for EXECUTION_SPEED must be 0 to opt OUT of EcoQoS"
        );

        let default_state = win_impl::eco_qos_default_state();
        assert_eq!(
            default_state.Version,
            PROCESS_POWER_THROTTLING_CURRENT_VERSION
        );
        assert_eq!(default_state.ControlMask, 0);
        assert_eq!(default_state.StateMask, 0);
    }

    #[cfg(windows)]
    #[test]
    fn live_windows_eco_qos_opt_out_and_raii_guard_succeed_cleanly() {
        // Direct startup helper must succeed cleanly on Windows 10 1709+ / Windows 11 (or
        // return Unsupported cleanly on ancient builds without panicking).
        let report = disable_process_power_throttling();
        assert!(
            matches!(
                report.status,
                PowerThrottlingStatus::Disabled | PowerThrottlingStatus::Unsupported
            ),
            "unexpected live ProcessPowerThrottling status: {report:?}"
        );
        if report.is_disabled() {
            assert_eq!(report.win32_error, None);
            // Repeated opt-out calls must remain idempotent.
            let repeat = disable_process_power_throttling();
            assert!(repeat.is_disabled());
            assert_eq!(repeat.win32_error, None);

            // Restore to default must also succeed cleanly.
            let restored = restore_default_process_power_throttling();
            assert_eq!(restored.status, PowerThrottlingStatus::SystemDefault);
            assert_eq!(restored.win32_error, None);

            // RAII guard opts out and restores cleanly on drop.
            {
                let guard = ProcessPowerThrottlingGuard::opt_out();
                assert!(guard.report().is_disabled());
            }
        }
    }
}
