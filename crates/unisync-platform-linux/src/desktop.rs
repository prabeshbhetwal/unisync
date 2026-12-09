//! Linux desktop native integration helpers:
//! - Native Open / Reveal (`org.freedesktop.FileManager1.ShowItems` + `xdg-open` error reporting)
//! - Auto-paste keystroke simulation (`xdotool` on X11, `wtype` on Wayland)
//! - Local Tesseract OCR (`OMP_THREAD_LIMIT=1` for low-latency recognition)
//! - XDG `.desktop` autostart management

use crate::media::format_single_file_uri;
use crate::{detect_display_backend, DisplayBackend, LinuxPlatformError};
use std::ffi::OsStr;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const XDG_OPEN_GRACE: Duration = Duration::from_millis(450);

fn launch_xdg_open(target: &OsStr) -> Result<(), LinuxPlatformError> {
    let mut child = Command::new("xdg-open")
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == ErrorKind::NotFound {
                LinuxPlatformError::ActionFailed(
                    "Install xdg-utils (`xdg-open`) to open items on Linux".into(),
                )
            } else {
                LinuxPlatformError::Io(e)
            }
        })?;

    let deadline = Instant::now() + XDG_OPEN_GRACE;
    loop {
        match child.try_wait()? {
            Some(status) => {
                if status.success() {
                    return Ok(());
                }
                let mut stderr = String::new();
                if let Some(mut pipe) = child.stderr.take() {
                    let _ = pipe.read_to_string(&mut stderr);
                }
                let detail = stderr.trim();
                return Err(LinuxPlatformError::ActionFailed(if detail.is_empty() {
                    format!("Linux couldn’t open this item (xdg-open exited with {status})")
                } else {
                    format!("Linux couldn’t open this item: {detail}")
                }));
            }
            None => {
                if Instant::now() >= deadline {
                    // Handler launched and remained running interactively; detach cleanly.
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    }
}

fn try_dbus_show_items(path: &Path) -> bool {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let uri = format_single_file_uri(&canonical);
    let escaped = uri.replace('\\', "\\\\").replace('\'', "\\'");
    let arg = format!("['{escaped}']");
    Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--timeout",
            "2",
            "--dest",
            "org.freedesktop.FileManager1",
            "--object-path",
            "/org/freedesktop/FileManager1",
            "--method",
            "org.freedesktop.FileManager1.ShowItems",
            &arg,
            "",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Opens a file/folder or reveals it in the Linux file manager.
///
/// Validates existence up front, prefers `org.freedesktop.FileManager1.ShowItems` for reveal
/// (highlighting the exact file in Nautilus/Dolphin/Nemo/Thunar), falls back to `xdg-open`,
/// and surfaces immediate `xdg-open` failures instead of silently swallowing them.
pub fn open_path_in_os(path: &Path, reveal_parent: bool) -> Result<(), LinuxPlatformError> {
    if !path.exists() {
        return Err(LinuxPlatformError::ActionFailed(format!(
            "File no longer exists: {}",
            path.display()
        )));
    }
    if reveal_parent {
        if try_dbus_show_items(path) {
            return Ok(());
        }
        let parent = path.parent().unwrap_or(path);
        return launch_xdg_open(parent.as_os_str());
    }
    launch_xdg_open(path.as_os_str())
}

/// Opens an HTTP/HTTPS URL in the user's default Linux browser via `xdg-open`.
pub fn open_url_in_os(url: &str) -> Result<(), LinuxPlatformError> {
    launch_xdg_open(OsStr::new(url))
}

/// Simulates `Ctrl+V` on Linux (`xdotool` on X11, `wtype` on Wayland).
pub fn simulate_paste_ctrl_v() -> Result<(), LinuxPlatformError> {
    match detect_display_backend() {
        DisplayBackend::X11 => {
            let output = Command::new("xdotool")
                .args(["key", "--clearmodifiers", "ctrl+v"])
                .output()
                .map_err(|e| {
                    if e.kind() == ErrorKind::NotFound {
                        LinuxPlatformError::ActionFailed(
                            "Install xdotool for automatic paste on X11, or press Ctrl+V.".into(),
                        )
                    } else {
                        LinuxPlatformError::Io(e)
                    }
                })?;
            if output.status.success() {
                Ok(())
            } else {
                let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
                Err(LinuxPlatformError::ActionFailed(if err.is_empty() {
                    format!("xdotool paste failed ({})", output.status)
                } else {
                    err
                }))
            }
        }
        DisplayBackend::Wayland => {
            let output = Command::new("wtype")
                .args(["-M", "ctrl", "-k", "v", "-m", "ctrl"])
                .output()
                .map_err(|e| {
                    if e.kind() == ErrorKind::NotFound {
                        LinuxPlatformError::ActionFailed(
                            "Automatic paste on Wayland requires wtype (or press Ctrl+V).".into(),
                        )
                    } else {
                        LinuxPlatformError::Io(e)
                    }
                })?;
            if output.status.success() {
                Ok(())
            } else {
                let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
                Err(LinuxPlatformError::ActionFailed(if err.is_empty() {
                    format!("wtype paste failed ({})", output.status)
                } else {
                    err
                }))
            }
        }
    }
}

/// Extracts text from raw image bytes using local Tesseract OCR.
///
/// Sets `OMP_THREAD_LIMIT=1` to avoid OpenMP thread-pool contention on multi-core Linux CPUs,
/// preserves diagnostic stderr messages, and tolerates `BrokenPipe` when Tesseract exits early.
pub fn recognize_text_from_image_bytes(bytes: &[u8]) -> Result<String, LinuxPlatformError> {
    if bytes.is_empty() {
        return Err(LinuxPlatformError::ActionFailed(
            "Image data is empty".into(),
        ));
    }
    let mut child = Command::new("tesseract")
        .args(["stdin", "stdout", "--psm", "3"])
        .env("OMP_THREAD_LIMIT", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == ErrorKind::NotFound {
                LinuxPlatformError::ActionFailed(
                    "Install Tesseract (`tesseract-ocr`) to extract text on Linux".into(),
                )
            } else {
                LinuxPlatformError::Io(e)
            }
        })?;

    let write_handle = if let Some(mut stdin) = child.stdin.take() {
        let payload = bytes.to_vec();
        Some(std::thread::spawn(move || stdin.write_all(&payload)))
    } else {
        None
    };

    let output = child.wait_with_output()?;
    if let Some(handle) = write_handle {
        if let Ok(Err(err)) = handle.join() {
            if err.kind() != ErrorKind::BrokenPipe && output.status.success() {
                return Err(LinuxPlatformError::Io(err));
            }
        }
    }
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(LinuxPlatformError::ActionFailed(if stderr.is_empty() {
            "Tesseract could not read this image".into()
        } else {
            format!("Tesseract could not read this image: {stderr}")
        }));
    }

    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Enables or disables XDG login autostart (`~/.config/autostart/unisync.desktop`).
pub fn set_autostart(enabled: bool, exec_path: &str) -> Result<PathBuf, LinuxPlatformError> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME").unwrap_or_default();
            PathBuf::from(home).join(".config")
        });
    let dir = base.join("autostart");
    let desktop_file = dir.join("unisync.desktop");
    if enabled {
        std::fs::create_dir_all(&dir)?;
        let exec_trimmed = exec_path.trim();
        let exec_cmd = if exec_trimmed.ends_with("--minimized") {
            exec_trimmed.to_string()
        } else if exec_trimmed.contains(' ') && !exec_trimmed.starts_with('"') {
            format!("\"{exec_trimmed}\" --minimized")
        } else {
            format!("{exec_trimmed} --minimized")
        };
        let content = format!(
            "[Desktop Entry]\nType=Application\nName=UniSync\nComment=Free E2EE Universal Clipboard\nExec={exec_cmd}\nX-GNOME-Autostart-enabled=true\n"
        );
        std::fs::write(&desktop_file, content)?;
    } else if desktop_file.exists() {
        std::fs::remove_file(&desktop_file)?;
    }
    Ok(desktop_file)
}
