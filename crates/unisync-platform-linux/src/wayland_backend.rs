//! Wayland clipboard reader & writer backed by `wl-paste` / `wl-copy`
//! (`zwlr_data_control` / `ext-data-control`), supporting multi-format capture
//! (Files, Images, HTML/RTF, UTF-8 Plain Text) and privacy-first target inspection.

use crate::media::{
    advertised_has_gnome_file_format, advertised_has_uri_list_format,
    decode_and_normalize_captured_image, decode_html_bytes, normalize_existing_linux_paths,
    parse_gnome_copied_files, parse_uri_list, resolve_linux_snapshot_disposition,
    trim_rtf_nul_padding, LinuxCaptureSelection, LinuxSnapshotDisposition,
};
use crate::state::{classify_backend_stderr, BackendFailureKind};
use crate::{LinuxClipboardSnapshot, LinuxPlatformError};
use std::io::{ErrorKind, Write};
use std::process::{Command, Output, Stdio};
use unisync_core::{
    evaluate_capture_policy, CaptureDecision, ClipboardProbe, PrivacyPolicyConfig,
};
use unisync_protocol::PlatformKind;

fn map_spawn_err(e: std::io::Error) -> LinuxPlatformError {
    if e.kind() == ErrorKind::NotFound {
        LinuxPlatformError::NoClipboardBackend
    } else {
        LinuxPlatformError::Io(e)
    }
}

fn handle_wl_output(output: Output) -> Result<Option<Vec<u8>>, LinuxPlatformError> {
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return match classify_backend_stderr(&stderr) {
            BackendFailureKind::CompositorUnsupported => {
                Err(LinuxPlatformError::CompositorUnsupported(stderr))
            }
            BackendFailureKind::DisplayOrBackendUnavailable => {
                Err(LinuxPlatformError::BackendUnavailable(stderr))
            }
            BackendFailureKind::EmptyOrUnsupportedType => Ok(None),
        };
    }
    if output.stdout.is_empty() {
        Ok(None)
    } else {
        Ok(Some(output.stdout))
    }
}

fn wl_list_types() -> Result<Option<Vec<String>>, LinuxPlatformError> {
    let output = Command::new("wl-paste")
        .arg("--list-types")
        .output()
        .map_err(map_spawn_err)?;
    let Some(bytes) = handle_wl_output(output)? else {
        return Ok(None);
    };
    let types: Vec<String> = String::from_utf8_lossy(&bytes)
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    if types.is_empty() {
        Ok(None)
    } else {
        Ok(Some(types))
    }
}

fn wl_read_type(mime: &str, no_newline: bool) -> Result<Option<Vec<u8>>, LinuxPlatformError> {
    let mut cmd = Command::new("wl-paste");
    if no_newline {
        cmd.arg("--no-newline");
    }
    cmd.args(["--type", mime]);
    let output = cmd.output().map_err(map_spawn_err)?;
    handle_wl_output(output)
}

fn find_mime<'a>(advertised: &'a [String], candidates: &[&str]) -> Option<&'a str> {
    for &wanted in candidates {
        if let Some(found) = advertised.iter().find(|m| m.eq_ignore_ascii_case(wanted)) {
            return Some(found.as_str());
        }
    }
    None
}

/// Reads a full multi-format snapshot from the Wayland clipboard via `wl-paste`.
///
/// Inspects `--list-types` and evaluates `evaluate_capture_policy` BEFORE reading payload bytes.
pub fn read_wayland_snapshot(
    policy: &PrivacyPolicyConfig,
) -> Result<Option<LinuxClipboardSnapshot>, LinuxPlatformError> {
    if !policy.excluded_app_substrings.is_empty() || !policy.excluded_app_ids.is_empty() {
        return Err(LinuxPlatformError::AttributionUnavailable);
    }

    let Some(advertised_formats) = wl_list_types()? else {
        return Ok(None);
    };

    let probe = ClipboardProbe {
        platform: Some(PlatformKind::Linux),
        advertised_formats: advertised_formats.clone(),
        ..Default::default()
    };

    if matches!(
        evaluate_capture_policy(&probe, policy),
        CaptureDecision::Ignore { .. }
    ) {
        return Ok(None);
    }

    // 1. Check File MIME targets first
    let mut has_file_uri = false;
    let mut raw_file_paths = Vec::new();
    if advertised_has_gnome_file_format(&advertised_formats) {
        if let Some(mime) = find_mime(&advertised_formats, &["x-special/gnome-copied-files"]) {
            if let Some(bytes) = wl_read_type(mime, true)? {
                let parsed = parse_gnome_copied_files(&bytes);
                has_file_uri |= parsed.has_file_uri;
                raw_file_paths.extend(parsed.paths);
            }
        }
    }
    if raw_file_paths.is_empty() && advertised_has_uri_list_format(&advertised_formats) {
        if let Some(mime) = find_mime(&advertised_formats, &["text/uri-list"]) {
            if let Some(bytes) = wl_read_type(mime, true)? {
                let parsed = parse_uri_list(&bytes);
                has_file_uri |= parsed.has_file_uri;
                raw_file_paths.extend(parsed.paths);
            }
        }
    }
    let existing_files = normalize_existing_linux_paths(raw_file_paths);

    if advertised_has_gnome_file_format(&advertised_formats) || has_file_uri {
        let after_types = wl_list_types()?;
        if after_types.as_ref() != Some(&advertised_formats) {
            return Err(LinuxPlatformError::TornRead);
        }
        return match resolve_linux_snapshot_disposition(
            &advertised_formats,
            has_file_uri,
            !existing_files.is_empty(),
            None,
            None,
            None,
            false,
        ) {
            LinuxSnapshotDisposition::Capture(LinuxCaptureSelection::Files) => {
                Ok(Some(LinuxClipboardSnapshot {
                    probe,
                    files: existing_files,
                    ..Default::default()
                }))
            }
            _ => Ok(None),
        };
    }

    // 2. Check Image MIME targets (exact binary bytes — do NOT alter trailing bytes)
    let mut image = None;
    for candidate in ["image/png", "image/jpeg", "image/tiff", "image/bmp", "image/x-ms-bmp"] {
        if let Some(mime) = find_mime(&advertised_formats, &[candidate]) {
            if let Some(bytes) = wl_read_type(mime, false)? {
                if let Some(decoded) = decode_and_normalize_captured_image(&bytes) {
                    image = Some(decoded);
                    break;
                }
            }
        }
    }

    // 3. Check HTML, RTF, and Plain Text
    let html = if let Some(mime) =
        find_mime(&advertised_formats, &["text/html", "text/html;charset=utf-8"])
    {
        wl_read_type(mime, true)?.and_then(|bytes| decode_html_bytes(&bytes))
    } else {
        None
    };

    let rtf = if let Some(mime) = find_mime(&advertised_formats, &["text/rtf", "application/rtf"]) {
        wl_read_type(mime, false)?.and_then(trim_rtf_nul_padding)
    } else {
        None
    };

    let mut plain_text = None;
    for candidate in [
        "text/plain;charset=utf-8",
        "text/plain; charset=utf-8",
        "UTF8_STRING",
        "text/plain",
        "text",
        "STRING",
    ] {
        if let Some(mime) = find_mime(&advertised_formats, &[candidate]) {
            if let Some(bytes) = wl_read_type(mime, true)? {
                let s = String::from_utf8_lossy(&bytes).into_owned();
                if !s.is_empty() {
                    plain_text = Some(s);
                    break;
                }
            }
        }
    }

    // Torn-read verification
    let after_types = wl_list_types()?;
    if after_types.as_ref() != Some(&advertised_formats) {
        return Err(LinuxPlatformError::TornRead);
    }

    match resolve_linux_snapshot_disposition(
        &advertised_formats,
        false,
        false,
        image.as_ref().map(|i| i.mime_type.as_str()),
        plain_text.as_deref(),
        html.as_deref(),
        rtf.is_some(),
    ) {
        LinuxSnapshotDisposition::Capture(LinuxCaptureSelection::Image) => {
            Ok(Some(LinuxClipboardSnapshot {
                probe,
                image,
                ..Default::default()
            }))
        }
        LinuxSnapshotDisposition::Capture(LinuxCaptureSelection::RichText) => {
            Ok(Some(LinuxClipboardSnapshot {
                probe,
                text: plain_text,
                html,
                rtf,
                ..Default::default()
            }))
        }
        _ => Ok(None),
    }
}

/// Writes exact bytes under a specific MIME type to the Wayland clipboard via `wl-copy`.
pub fn write_wayland_mime(mime: &str, data: &[u8]) -> Result<(), LinuxPlatformError> {
    let mut child = Command::new("wl-copy")
        .args(["--type", mime])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(map_spawn_err)?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(data)?;
    }
    let status = child.wait()?;
    if !status.success() {
        return Err(LinuxPlatformError::BackendUnavailable(format!(
            "wl-copy --type {mime} exited with status {status}"
        )));
    }
    Ok(())
}
