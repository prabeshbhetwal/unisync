use crate::{lock_unpoisoned, overlay_windows, AppState};
use tauri::{AppHandle, Manager};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PasteTarget {
    #[cfg(windows)]
    Windows { hwnd: isize, pid: u32 },
    #[cfg(target_os = "macos")]
    Mac(i32),
    #[cfg(target_os = "linux")]
    X11(u32),
    #[cfg(target_os = "linux")]
    Wayland(wayland::Target),
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use self::windows::ForegroundTracker;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
pub(crate) use self::x11::x11_paste_available;

pub(crate) fn capture_external() -> Option<PasteTarget> {
    #[cfg(windows)]
    {
        windows::target_for_window(unisync_platform_windows::get_foreground_hwnd()?)
    }
    #[cfg(target_os = "macos")]
    {
        let pid = macos::focused_pid()?;
        if pid as u32 == std::process::id() {
            return None;
        }
        unisync_platform_macos::remember_frontmost_app();
        Some(PasteTarget::Mac(pid))
    }
    #[cfg(target_os = "linux")]
    {
        if unisync_platform_linux::detect_display_backend()
            == unisync_platform_linux::DisplayBackend::Wayland
        {
            return wayland::capture().map(PasteTarget::Wayland);
        }
        let window = unisync_platform_linux::get_linux_cursor_anchor().active_window?;
        let is_unisync = [&window.wm_class, &window.wm_instance]
            .into_iter()
            .flatten()
            .any(|name| name.to_ascii_lowercase().contains("unisync"));
        (!is_unisync && !window.app_name.eq_ignore_ascii_case("unisync"))
            .then_some(PasteTarget::X11(window.window_id))
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    None
}

pub(super) fn select(
    app: &AppHandle,
    state: &AppState,
    source: Option<&str>,
) -> Option<PasteTarget> {
    let main_target = || *lock_unpoisoned(&state.last_external_paste_target);
    match source {
        Some(overlay_windows::MAIN_WINDOW_LABEL) => main_target(),
        Some(label) if overlay_windows::QUICK_OVERLAY_LABELS.contains(&label) => {
            state.overlays.paste_target()
        }
        Some(overlay_windows::AMBIENT_HUD_LABEL) => capture_external().or_else(main_target),
        Some(overlay_windows::SHELF_POPOVER_LABEL) => {
            state.overlays.paste_target().or_else(main_target)
        }
        _ => capture_external().or_else(|| {
            if overlay_windows::QUICK_OVERLAY_LABELS.iter().any(|label| {
                app.get_webview_window(label)
                    .is_some_and(|window| window.is_focused().unwrap_or(false))
            }) {
                state.overlays.paste_target()
            } else {
                main_target()
            }
        }),
    }
}

/// Called only after the clipboard write succeeds, while the caller holds the paste lock.
pub(super) async fn send(
    app: &AppHandle,
    state: &AppState,
    source: Option<&str>,
    target: Option<PasteTarget>,
) -> Result<(), String> {
    if state
        .quit_requested
        .load(std::sync::atomic::Ordering::Acquire)
        || state
            .shutting_down
            .load(std::sync::atomic::Ordering::Acquire)
    {
        return Err("Copied to the clipboard. UniSync is shutting down.".into());
    }
    #[cfg(target_os = "macos")]
    if target.is_none() && !unisync_platform_macos::is_accessibility_trusted(false) {
        let _ =
            tokio::task::spawn_blocking(|| unisync_platform_macos::is_accessibility_trusted(true))
                .await;
        return Err(MAC_ACCESSIBILITY_REQUIRED.into());
    }
    let target = target.ok_or_else(|| COPY_ONLY.to_string())?;

    if source == Some(overlay_windows::MAIN_WINDOW_LABEL) || source.is_none() {
        if let Some(main) = app.get_webview_window(overlay_windows::MAIN_WINDOW_LABEL) {
            if main.is_focused().unwrap_or(false) {
                main.hide().map_err(|_| COPY_ONLY)?;
            }
        }
    }
    if source == Some(overlay_windows::SHELF_POPOVER_LABEL) {
        overlay_windows::hide_shelf_popover(app, &state.overlays);
    }
    if source != Some(overlay_windows::MAIN_WINDOW_LABEL) {
        overlay_windows::hide_quick_overlay(app, &state.overlays);
    }

    tokio::task::spawn_blocking(move || match target {
        #[cfg(windows)]
        PasteTarget::Windows { hwnd, pid } => windows::paste_to_focused(hwnd, pid),
        #[cfg(target_os = "macos")]
        PasteTarget::Mac(pid) => {
            use unisync_platform_macos::{
                deactivate_and_restore_previous_app, is_accessibility_trusted,
            };
            if !is_accessibility_trusted(true) {
                return Err(MAC_ACCESSIBILITY_REQUIRED.into());
            }
            if macos::focused_pid() != Some(pid) {
                if !deactivate_and_restore_previous_app() {
                    return Err(COPY_ONLY.into());
                }
                std::thread::sleep(std::time::Duration::from_millis(60));
            }
            macos::paste_to_focused(pid).ok_or_else(|| COPY_ONLY.into())
        }
        #[cfg(target_os = "linux")]
        PasteTarget::X11(xid) => x11::paste_to_focused(xid),
        #[cfg(target_os = "linux")]
        PasteTarget::Wayland(target) => wayland::paste_to_focused(target),
    })
    .await
    .map_err(|_| COPY_ONLY.to_string())?
}

const COPY_ONLY: &str =
    "Copied to the clipboard. UniSync could not verify the target's focus. Use your system paste shortcut.";
#[cfg(target_os = "macos")]
const MAC_ACCESSIBILITY_REQUIRED: &str =
    "Copied to the clipboard. Accessibility permission is needed for automatic paste. Use Command+V.";

#[cfg(any(windows, test))]
fn send_if_focused(
    focused: impl FnOnce() -> bool,
    inject: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if focused() {
        inject()
    } else {
        Err(COPY_ONLY.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_mismatch_never_dispatches_a_paste() {
        let result = send_if_focused(|| false, || panic!("focus mismatch injected a paste"));
        assert_eq!(result, Err(COPY_ONLY.into()));
        assert!(send_if_focused(|| true, || Ok(())).is_ok());
    }
}
