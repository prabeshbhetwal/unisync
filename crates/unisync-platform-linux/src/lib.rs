//! Native Linux platform bridge for UniSync.
//!
//! Supports both Wayland (`wl-paste` / `wl-copy` via `zwlr_data_control` / `ext-data-control`)
//! and X11 (`xclip` / `xsel`), XDG `.desktop` autostart management, and Freedesktop
//! `org.freedesktop.secrets` integration hooks.

pub mod state;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum LinuxPlatformError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("no clipboard utility found (install wl-clipboard for Wayland or xclip/xsel for X11)")]
    NoClipboardBackend,
    #[error("clipboard backend temporarily unavailable: {0}")]
    BackendUnavailable(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayBackend {
    Wayland,
    X11,
}

#[cfg(target_os = "linux")]
mod platform {
    use super::state::{
        abort_global_self_write, begin_global_self_write, classify_backend_stderr,
        global_self_write_tracker, BackendFailureKind, LinuxMonitorState, LinuxPollDecision,
    };
    use super::{DisplayBackend, LinuxPlatformError};
    use std::io::ErrorKind;
    use std::path::PathBuf;
    use std::process::{Command, Output, Stdio};
    use std::sync::Arc;
    use tracing::{debug, info, warn};
    use unisync_core::{ClipboardProbe, UniSyncEngine};
    use unisync_protocol::PlatformKind;

    pub fn detect_display_backend() -> DisplayBackend {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            DisplayBackend::Wayland
        } else {
            DisplayBackend::X11
        }
    }

    fn handle_read_output(output: Output) -> Result<Option<String>, LinuxPlatformError> {
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return match classify_backend_stderr(&stderr) {
                BackendFailureKind::DisplayOrBackendUnavailable => {
                    Err(LinuxPlatformError::BackendUnavailable(stderr))
                }
                BackendFailureKind::EmptyOrUnsupportedType => Ok(None),
            };
        }
        let text = String::from_utf8_lossy(&output.stdout).to_string();
        if text.is_empty() {
            Ok(None)
        } else {
            Ok(Some(text))
        }
    }

    /// Reads current UTF-8 clipboard text using Wayland (`wl-paste`) or X11 (`xclip` / `xsel`).
    pub fn read_clipboard_text() -> Result<Option<String>, LinuxPlatformError> {
        let backend = detect_display_backend();
        match backend {
            DisplayBackend::Wayland => {
                let output = Command::new("wl-paste")
                    .args(["--no-newline", "--type", "text/plain;charset=utf-8"])
                    .output()
                    .map_err(|e| {
                        if e.kind() == ErrorKind::NotFound {
                            LinuxPlatformError::NoClipboardBackend
                        } else {
                            LinuxPlatformError::Io(e)
                        }
                    })?;
                handle_read_output(output)
            }
            DisplayBackend::X11 => match Command::new("xclip")
                .args(["-o", "-selection", "clipboard"])
                .output()
            {
                Ok(output) => handle_read_output(output),
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    let output = Command::new("xsel")
                        .args(["--clipboard", "--output"])
                        .output()
                        .map_err(|e2| {
                            if e2.kind() == ErrorKind::NotFound {
                                LinuxPlatformError::NoClipboardBackend
                            } else {
                                LinuxPlatformError::Io(e2)
                            }
                        })?;
                    handle_read_output(output)
                }
                Err(e) => Err(LinuxPlatformError::Io(e)),
            },
        }
    }

    fn spawn_write_command(backend: DisplayBackend) -> Result<std::process::Child, LinuxPlatformError> {
        match backend {
            DisplayBackend::Wayland => Command::new("wl-copy")
                .args(["--type", "text/plain;charset=utf-8"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| {
                    if e.kind() == ErrorKind::NotFound {
                        LinuxPlatformError::NoClipboardBackend
                    } else {
                        LinuxPlatformError::Io(e)
                    }
                }),
            DisplayBackend::X11 => match Command::new("xclip")
                .args(["-i", "-selection", "clipboard"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(child) => Ok(child),
                Err(e) if e.kind() == ErrorKind::NotFound => Command::new("xsel")
                    .args(["--clipboard", "--input"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .map_err(|e2| {
                        if e2.kind() == ErrorKind::NotFound {
                            LinuxPlatformError::NoClipboardBackend
                        } else {
                            LinuxPlatformError::Io(e2)
                        }
                    }),
                Err(e) => Err(LinuxPlatformError::Io(e)),
            },
        }
    }

    /// Writes UTF-8 text to the Linux clipboard using Wayland (`wl-copy`) or X11 (`xclip` / `xsel`),
    /// registering the payload hash beforehand so `spawn_linux_clipboard_monitor` never echoes
    /// UniSync's own write back into the circle.
    pub fn write_clipboard_text(text: &str) -> Result<(), LinuxPlatformError> {
        use std::io::Write;

        let backend = detect_display_backend();
        let write_gen = begin_global_self_write(text);

        let write_result = (|| -> Result<(), LinuxPlatformError> {
            let mut child = spawn_write_command(backend)?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(text.as_bytes())?;
            }
            let status = child.wait()?;
            if !status.success() {
                return Err(LinuxPlatformError::BackendUnavailable(format!(
                    "clipboard write command exited with status {status}"
                )));
            }
            Ok(())
        })();

        if write_result.is_err() {
            abort_global_self_write(write_gen);
        }
        write_result
    }

    /// Spawns a resilient clipboard monitor task feeding changes into `UniSyncEngine`.
    ///
    /// - Suppresses self-written text from `write_clipboard_text` to eliminate echo loops.
    /// - Recovers automatically with bounded exponential backoff if the clipboard utility or
    ///   display session is temporarily unavailable (never permanently exiting).
    pub fn spawn_linux_clipboard_monitor(
        engine: Arc<UniSyncEngine>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut monitor_state = LinuxMonitorState::new();
            info!(
                "Linux clipboard monitor started (backend={:?})",
                detect_display_backend()
            );

            loop {
                let poll_res = tokio::task::spawn_blocking(read_clipboard_text).await;
                let normalized: Result<Option<String>, String> = match poll_res {
                    Ok(Ok(opt)) => Ok(opt),
                    Ok(Err(e)) => Err(e.to_string()),
                    Err(join_err) => Err(format!("clipboard read task failed: {join_err}")),
                };

                let decision = {
                    let mut tracker = global_self_write_tracker()
                        .lock()
                        .expect("linux self-write tracker lock");
                    let poll_input: Result<Option<String>, &str> = match &normalized {
                        Ok(opt) => Ok(opt.clone()),
                        Err(msg) => Err(msg.as_str()),
                    };
                    monitor_state.on_poll_result(poll_input, &mut tracker)
                };

                let next_delay = match decision {
                    LinuxPollDecision::Capture {
                        text,
                        recovered,
                        next_delay,
                    } => {
                        if recovered {
                            info!("linux clipboard monitor recovered");
                        }
                        let probe = ClipboardProbe {
                            platform: Some(PlatformKind::Linux),
                            ..Default::default()
                        };
                        if let Err(e) = engine.capture_local_text(text, None, None, &probe).await {
                            debug!("linux capture skipped: {e}");
                        }
                        next_delay
                    }
                    LinuxPollDecision::SuppressedSelfWrite {
                        recovered,
                        next_delay,
                    } => {
                        if recovered {
                            info!("linux clipboard monitor recovered");
                        }
                        debug!("suppressed Linux clipboard self-write echo");
                        next_delay
                    }
                    LinuxPollDecision::Skip {
                        recovered,
                        next_delay,
                    } => {
                        if recovered {
                            info!("linux clipboard monitor recovered");
                        }
                        next_delay
                    }
                    LinuxPollDecision::Unavailable {
                        newly_unavailable,
                        next_delay,
                    } => {
                        if newly_unavailable {
                            let reason = normalized.err().unwrap_or_default();
                            warn!(
                                retry_ms = next_delay.as_millis() as u64,
                                "linux clipboard monitor temporarily unavailable ({reason}); will retry"
                            );
                        }
                        next_delay
                    }
                };

                tokio::time::sleep(next_delay).await;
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
}

#[cfg(target_os = "linux")]
pub use platform::{
    detect_display_backend, read_clipboard_text, set_autostart, spawn_linux_clipboard_monitor,
    write_clipboard_text,
};
