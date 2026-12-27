//! Linux desktop native integration helpers:
//! - Native Open / Reveal (`org.freedesktop.FileManager1.ShowItems` + `xdg-open` error reporting
//!   with detached stderr-draining reaper so launched GUI apps never die from `SIGPIPE` or become zombies)
//! - Auto-paste keystroke simulation (`xdotool` on X11, `wtype` on Wayland) with bounded timeouts
//! - Local Tesseract OCR (`OMP_THREAD_LIMIT=1`) with bounded timeout
//! - XDG `.desktop` autostart management with proper Exec escaping

use crate::media::format_single_file_uri;
use crate::state::{render_xdg_autostart_desktop_entry, resolve_xdg_autostart_dir};
use crate::{detect_display_backend, DisplayBackend, LinuxPlatformError};
use std::ffi::OsStr;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const XDG_OPEN_GRACE: Duration = Duration::from_millis(450);
const PASTE_SIM_TIMEOUT: Duration = Duration::from_secs(5);
const TESSERACT_TIMEOUT: Duration = Duration::from_secs(20);

fn wait_child_with_timeout(
    mut child: Child,
    timeout: Duration,
    tool_name: &str,
) -> Result<(ExitStatus, Vec<u8>, Vec<u8>), LinuxPlatformError> {
    let stdout_handle = child.stdout.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });
    let stderr_handle = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(h) = stdout_handle {
                        let _ = h.join();
                    }
                    if let Some(h) = stderr_handle {
                        let _ = h.join();
                    }
                    return Err(LinuxPlatformError::ActionFailed(format!(
                        "{tool_name} timed out after {}s",
                        timeout.as_secs()
                    )));
                }
                std::thread::sleep(Duration::from_millis(15));
            }
        }
    };

    let stdout = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    Ok((status, stdout, stderr))
}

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

    // Drain stderr continuously in a helper thread and keep the read-end open until EOF even
    // after XDG_OPEN_GRACE or exit 0, so GUI apps inheriting stderr never receive SIGPIPE and
    // launch_xdg_open never hangs waiting for a detached GUI app to close stderr.
    let stderr_buf = Arc::new(Mutex::new(Vec::<u8>::new()));
    let stderr_done = Arc::new(AtomicBool::new(false));
    let stderr_reader = child.stderr.take().map(|mut pipe| {
        let capture = stderr_buf.clone();
        let done = stderr_done.clone();
        std::thread::spawn(move || {
            let mut chunk = [0u8; 4096];
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if let Ok(mut buf) = capture.lock() {
                            if buf.len() < 8192 {
                                let room = 8192 - buf.len();
                                buf.extend_from_slice(&chunk[..n.min(room)]);
                            }
                        }
                    }
                }
            }
            done.store(true, Ordering::Release);
        })
    });

    let deadline = Instant::now() + XDG_OPEN_GRACE;
    loop {
        match child.try_wait()? {
            Some(status) => {
                if status.success() {
                    // Detach stderr_reader so any forked GUI app inheriting stderr keeps draining.
                    let _ = stderr_reader;
                    return Ok(());
                }
                let drain_deadline = Instant::now() + Duration::from_millis(250);
                while !stderr_done.load(Ordering::Acquire) && Instant::now() < drain_deadline {
                    std::thread::sleep(Duration::from_millis(10));
                }
                let _ = stderr_reader;
                let raw = stderr_buf
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                let stderr = String::from_utf8_lossy(&raw);
                let detail = stderr.trim();
                return Err(LinuxPlatformError::ActionFailed(if detail.is_empty() {
                    format!("Linux couldn’t open this item (xdg-open exited with {status})")
                } else {
                    format!("Linux couldn’t open this item: {detail}")
                }));
            }
            None => {
                if Instant::now() >= deadline {
                    // Handler launched and remained running interactively: reap in background so
                    // we never leak `<defunct>` zombies or drop stderr causing SIGPIPE.
                    let _ = std::thread::Builder::new()
                        .name("unisync-xdg-reaper".into())
                        .spawn(move || {
                            let _ = child.wait();
                            if let Some(h) = stderr_reader {
                                let _ = h.join();
                            }
                        });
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

/// Simulates `Ctrl+V` on Linux (`xdotool` on X11, `wtype` on Wayland) with bounded timeouts.
pub fn simulate_paste_ctrl_v() -> Result<(), LinuxPlatformError> {
    match detect_display_backend() {
        DisplayBackend::X11 => {
            let child = Command::new("xdotool")
                .args(["key", "--clearmodifiers", "ctrl+v"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| {
                    if e.kind() == ErrorKind::NotFound {
                        LinuxPlatformError::ActionFailed(
                            "Install xdotool for automatic paste on X11, or press Ctrl+V.".into(),
                        )
                    } else {
                        LinuxPlatformError::Io(e)
                    }
                })?;
            let (status, _stdout, stderr) =
                wait_child_with_timeout(child, PASTE_SIM_TIMEOUT, "xdotool")?;
            if status.success() {
                Ok(())
            } else {
                let err = String::from_utf8_lossy(&stderr).trim().to_string();
                Err(LinuxPlatformError::ActionFailed(if err.is_empty() {
                    format!("xdotool paste failed ({status})")
                } else {
                    err
                }))
            }
        }
        DisplayBackend::Wayland => {
            // Explicitly release shift/alt/logo before injecting ctrl+v so global hotkeys
            // never accidentally trigger Ctrl+Shift+V inside the target Wayland app.
            let child = Command::new("wtype")
                .args([
                    "-m", "shift", "-m", "alt", "-m", "logo", "-M", "ctrl", "-k", "v", "-m", "ctrl",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| {
                    if e.kind() == ErrorKind::NotFound {
                        LinuxPlatformError::ActionFailed(
                            "Automatic paste on Wayland requires wtype on wlroots compositors (or press Ctrl+V).".into(),
                        )
                    } else {
                        LinuxPlatformError::Io(e)
                    }
                })?;
            let (status, _stdout, stderr) =
                wait_child_with_timeout(child, PASTE_SIM_TIMEOUT, "wtype")?;
            if status.success() {
                Ok(())
            } else {
                let err = String::from_utf8_lossy(&stderr).trim().to_string();
                Err(LinuxPlatformError::ActionFailed(if err.is_empty() {
                    format!("wtype paste failed ({status}) — press Ctrl+V manually on GNOME/KDE Wayland")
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
/// enforces a 20s timeout, preserves diagnostic stderr messages, and tolerates `BrokenPipe`.
pub fn recognize_text_from_image_bytes(bytes: &[u8]) -> Result<String, LinuxPlatformError> {
    if bytes.is_empty() {
        return Err(LinuxPlatformError::ActionFailed(
            "Image data is empty".into(),
        ));
    }
    let mut command = Command::new("tesseract");
    command.args(["stdin", "stdout", "--psm", "3"]);
    if let Some(language) = installed_ocr_language() {
        command.args(["-l", language]);
    }
    let mut child = command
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

    let (status, stdout, stderr) =
        wait_child_with_timeout(child, TESSERACT_TIMEOUT, "tesseract")?;
    if let Some(handle) = write_handle {
        if let Ok(Err(err)) = handle.join() {
            if err.kind() != ErrorKind::BrokenPipe && status.success() {
                return Err(LinuxPlatformError::Io(err));
            }
        }
    }
    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr).trim().to_string();
        return Err(LinuxPlatformError::ActionFailed(if stderr.is_empty() {
            "Tesseract could not read this image".into()
        } else {
            format!("Tesseract could not read this image: {stderr}")
        }));
    }

    Ok(String::from_utf8_lossy(&stdout).trim().to_owned())
}

fn installed_ocr_language() -> Option<&'static str> {
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))?;
    let language = match locale.split(['_', '.', '@']).next()? {
        "ar" => "ara",
        "bn" => "ben",
        "de" => "deu",
        "es" => "spa",
        "fr" => "fra",
        "hi" => "hin",
        "it" => "ita",
        "ja" => "jpn",
        "ko" => "kor",
        "ne" => "nep",
        "nl" => "nld",
        "pl" => "pol",
        "pt" => "por",
        "ru" => "rus",
        "tr" => "tur",
        "uk" => "ukr",
        "vi" => "vie",
        "zh" if locale.starts_with("zh_TW") || locale.starts_with("zh_HK") => "chi_tra",
        "zh" => "chi_sim",
        _ => return None,
    };
    let child = Command::new("tesseract")
        .arg("--list-langs")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let (status, stdout, _) =
        wait_child_with_timeout(child, Duration::from_secs(2), "tesseract --list-langs").ok()?;
    (status.success() && String::from_utf8_lossy(&stdout).lines().any(|line| line.trim() == language))
        .then_some(language)
}

/// Enables or disables XDG login autostart (`~/.config/autostart/unisync.desktop`).
pub fn set_autostart(enabled: bool, exec_path: &str) -> Result<PathBuf, LinuxPlatformError> {
    let dir = resolve_xdg_autostart_dir(
        std::env::var_os("XDG_CONFIG_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
    .map_err(|msg| LinuxPlatformError::ActionFailed(msg.into()))?;
    let desktop_file = dir.join("unisync.desktop");
    if enabled {
        let appimage = std::env::var_os("APPIMAGE").map(PathBuf::from);
        let exec_path = match appimage.as_deref().filter(|path| path.is_absolute()) {
            Some(path) => path.to_str().ok_or_else(|| {
                LinuxPlatformError::ActionFailed("AppImage path is not valid UTF-8".into())
            })?,
            None => exec_path,
        };
        let content = render_xdg_autostart_desktop_entry(exec_path)
            .map_err(|msg| LinuxPlatformError::ActionFailed(msg.into()))?;
        std::fs::create_dir_all(&dir)?;
        let tmp_file = dir.join("unisync.desktop.tmp");
        std::fs::write(&tmp_file, content)?;
        std::fs::rename(&tmp_file, &desktop_file)?;
    } else if desktop_file.exists() {
        std::fs::remove_file(&desktop_file)?;
    }
    Ok(desktop_file)
}
