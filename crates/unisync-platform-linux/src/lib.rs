//! Native Linux platform bridge for UniSync.
//!
//! Supports both Wayland (`wl-paste` / `wl-copy` via `zwlr_data_control` / `ext-data-control`)
//! and X11 (`xclip` / `xsel`), XDG `.desktop` autostart management, and Freedesktop
//! `org.freedesktop.secrets` integration hooks.

#![cfg(target_os = "linux")]

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tracing::{debug, info, warn};
use unisync_core::{ClipboardProbe, UniSyncEngine};
use unisync_protocol::PlatformKind;

#[derive(Debug, Error)]
pub enum LinuxPlatformError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("no clipboard utility found (install wl-clipboard for Wayland or xclip for X11)")]
    NoClipboardBackend,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayBackend {
    Wayland,
    X11,
}

pub fn detect_display_backend() -> DisplayBackend {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        DisplayBackend::Wayland
    } else {
        DisplayBackend::X11
    }
}

/// Reads current UTF-8 clipboard text using Wayland (`wl-paste`) or X11 (`xclip`).
pub fn read_clipboard_text() -> Result<Option<String>, LinuxPlatformError> {
    let backend = detect_display_backend();
    let out = match backend {
        DisplayBackend::Wayland => Command::new("wl-paste")
            .args(["--no-newline", "--type", "text/plain;charset=utf-8"])
            .output(),
        DisplayBackend::X11 => Command::new("xclip")
            .args(["-o", "-selection", "clipboard"])
            .output(),
    };
    let output = out.map_err(|_| LinuxPlatformError::NoClipboardBackend)?;
    if !output.status.success() {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    if text.is_empty() {
        Ok(None)
    } else {
        Ok(Some(text))
    }
}

/// Writes UTF-8 text to the Linux clipboard using Wayland (`wl-copy`) or X11 (`xclip`).
pub fn write_clipboard_text(text: &str) -> Result<(), LinuxPlatformError> {
    use std::io::Write;
    let backend = detect_display_backend();
    let mut child = match backend {
        DisplayBackend::Wayland => Command::new("wl-copy")
            .args(["--type", "text/plain;charset=utf-8"])
            .stdin(Stdio::piped())
            .spawn(),
        DisplayBackend::X11 => Command::new("xclip")
            .args(["-i", "-selection", "clipboard"])
            .stdin(Stdio::piped())
            .spawn(),
    }
    .map_err(|_| LinuxPlatformError::NoClipboardBackend)?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(text.as_bytes())?;
    }
    let _ = child.wait();
    Ok(())
}

/// Spawns a lightweight clipboard monitor task feeding changes into `UniSyncEngine`.
pub fn spawn_linux_clipboard_monitor(
    engine: Arc<UniSyncEngine>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut last_hash: Option<[u8; 32]> = None;
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        info!(
            "Linux clipboard monitor started (backend={:?})",
            detect_display_backend()
        );
        loop {
            tick.tick().await;
            match tokio::task::spawn_blocking(read_clipboard_text).await {
                Ok(Ok(Some(text))) => {
                    let h = *blake3::hash(text.as_bytes()).as_bytes();
                    if last_hash == Some(h) {
                        continue;
                    }
                    last_hash = Some(h);
                    let probe = ClipboardProbe {
                        platform: Some(PlatformKind::Linux),
                        ..Default::default()
                    };
                    if let Err(e) = engine.capture_local_text(text, None, None, &probe).await {
                        debug!("linux capture skipped: {e}");
                    }
                }
                Ok(Err(e)) => {
                    warn!("linux clipboard monitor unavailable: {e}");
                    break;
                }
                _ => {}
            }
        }
    })
}

/// Enables or disables XDG login autostart (`~/.config/autostart/unisync.desktop`).
pub fn set_autostart(enabled: bool, exec_path: &str) -> Result<PathBuf, LinuxPlatformError> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME").unwrap_or_default();
            PathBuf::from(home).join(".config")
        });
    let dir = base.join("autostart");
    let desktop_file = dir.join("unisync.desktop");
    if enabled {
        std::fs::create_dir_all(&dir)?;
        let content = format!(
            "[Desktop Entry]\nType=Application\nName=UniSync\nComment=Free E2EE Universal Clipboard\nExec={exec_path}\nX-GNOME-Autostart-enabled=true\n"
        );
        std::fs::write(&desktop_file, content)?;
    } else if desktop_file.exists() {
        std::fs::remove_file(&desktop_file)?;
    }
    Ok(desktop_file)
}
