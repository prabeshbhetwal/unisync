use std::path::PathBuf;
#[cfg(not(target_os = "linux"))]
use unisync_core::{evaluate_capture_policy, CaptureDecision};
use unisync_core::{ClipboardProbe, PrivacyPolicyConfig};

pub type CapturedImageTuple = (Vec<u8>, String, Option<u32>, Option<u32>);

#[derive(Default)]
pub struct Snapshot {
    pub probe: ClipboardProbe,
    pub text: Option<String>,
    pub html: Option<String>,
    pub rtf: Option<Vec<u8>>,
    pub image: Option<CapturedImageTuple>,
    pub files: Vec<PathBuf>,
    /// On Windows: Win32 clipboard sequence number observed for this snapshot so the background
    /// listener can mark it captured and avoid duplicate capture.
    #[cfg(windows)]
    pub win32_seq: Option<u32>,
}

#[cfg(not(target_os = "linux"))]
fn permitted(probe: &ClipboardProbe, policy: &PrivacyPolicyConfig) -> bool {
    !matches!(
        evaluate_capture_policy(probe, policy),
        CaptureDecision::Ignore { .. }
    )
}

#[cfg(target_os = "macos")]
pub fn read(policy: &PrivacyPolicyConfig) -> Result<Snapshot, String> {
    use unisync_platform_macos::clipboard::{probe_pasteboard, read_pasteboard_snapshot};
    use unisync_platform_macos::clipboard_logic::{
        normalize_existing_macos_paths, resolve_macos_snapshot_disposition, MacosCaptureSelection,
        MacosSnapshotDisposition,
    };
    let before = probe_pasteboard().map_err(|e| e.to_string())?;
    if before.torn_read || !permitted(&before.probe, policy) {
        return Ok(Snapshot::default());
    }
    let data = read_pasteboard_snapshot().map_err(|e| e.to_string())?;
    if data.torn_read || before.after_change_count != data.before_change_count {
        return Err("The clipboard changed. Try capturing again.".into());
    }
    let has_raw_files = !data.file_paths.is_empty();
    let existing_files = normalize_existing_macos_paths(data.file_paths);
    let disposition = resolve_macos_snapshot_disposition(
        &data.probe.advertised_formats,
        has_raw_files,
        !existing_files.is_empty(),
        data.image.as_ref().map(|i| i.mime_type.as_str()),
        data.plain_text.as_deref(),
        data.html.as_deref(),
        data.rtf.is_some(),
    );
    match disposition {
        MacosSnapshotDisposition::Capture(MacosCaptureSelection::Files) => Ok(Snapshot {
            probe: data.probe,
            files: existing_files,
            ..Default::default()
        }),
        MacosSnapshotDisposition::Capture(MacosCaptureSelection::Image) => Ok(Snapshot {
            probe: data.probe,
            image: data
                .image
                .map(|image| (image.bytes, image.mime_type, image.width, image.height)),
            ..Default::default()
        }),
        MacosSnapshotDisposition::Capture(MacosCaptureSelection::RichText) => Ok(Snapshot {
            probe: data.probe,
            text: data.plain_text,
            html: data.html,
            rtf: data.rtf,
            ..Default::default()
        }),
        MacosSnapshotDisposition::RetryPromisedPayload => {
            Err("The clipboard file is not ready yet. Try capturing again.".into())
        }
        MacosSnapshotDisposition::Capture(MacosCaptureSelection::Empty)
        | MacosSnapshotDisposition::IgnoreEmpty => Ok(Snapshot {
            probe: data.probe,
            ..Default::default()
        }),
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::collections::HashMap;
    use std::ffi::{c_void, OsString};
    use std::os::windows::ffi::OsStringExt;
    use std::ptr::null_mut;
    use unisync_protocol::PlatformKind;

    type Handle = *mut c_void;
    const CF_TIFF: u32 = 6;
    const CF_DIB: u32 = 8;
    const CF_UNICODETEXT: u32 = 13;
    const CF_HDROP: u32 = 15;
    const CF_DIBV5: u32 = 17;
    const MAX_BYTES: usize = 64 * 1024 * 1024;

    #[link(name = "user32")]
    extern "system" {
        fn OpenClipboard(window: Handle) -> i32;
        fn CloseClipboard() -> i32;
        fn GetClipboardOwner() -> Handle;
        fn GetClipboardSequenceNumber() -> u32;
        fn GetWindowThreadProcessId(window: Handle, process: *mut u32) -> u32;
        fn EnumClipboardFormats(format: u32) -> u32;
        fn GetClipboardFormatNameW(format: u32, name: *mut u16, max: i32) -> i32;
        fn GetClipboardData(format: u32) -> Handle;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        fn QueryFullProcessImageNameW(
            process: Handle,
            flags: u32,
            name: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn CloseHandle(handle: Handle) -> i32;
        fn GlobalLock(handle: Handle) -> Handle;
        fn GlobalUnlock(handle: Handle) -> i32;
        fn GlobalSize(handle: Handle) -> usize;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn DragQueryFileW(drop: Handle, index: u32, name: *mut u16, max: u32) -> u32;
    }

    struct Clipboard;
    impl Drop for Clipboard {
        fn drop(&mut self) {
            unsafe { CloseClipboard() };
        }
    }

    pub(super) fn lookup_format_ci(formats: &HashMap<String, u32>, wanted: &str) -> Option<u32> {
        formats.get(&wanted.to_ascii_lowercase()).copied()
    }

    pub(super) fn canonicalize_privacy_format_name(name: &str) -> String {
        if name.eq_ignore_ascii_case("ExcludeClipboardContentFromMonitorProcessing") {
            "ExcludeClipboardContentFromMonitorProcessing".to_string()
        } else if name.eq_ignore_ascii_case("Clipboard Viewer Ignore") {
            "Clipboard Viewer Ignore".to_string()
        } else if name.eq_ignore_ascii_case(unisync_core::ORIGIN_MARKER_WINDOWS) {
            unisync_core::ORIGIN_MARKER_WINDOWS.to_string()
        } else {
            name.to_string()
        }
    }

    fn source_name() -> Option<String> {
        let owner = unsafe { GetClipboardOwner() };
        if owner.is_null() {
            return None;
        }
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(owner, &mut pid) };
        if pid == 0 {
            return None;
        }
        let process = unsafe { OpenProcess(0x1000, 0, pid) };
        if process.is_null() {
            return None;
        }
        let mut name = vec![0u16; 32768];
        let mut len = name.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &mut len) };
        unsafe { CloseHandle(process) };
        if ok == 0 || len == 0 {
            return None;
        }
        PathBuf::from(OsString::from_wide(&name[..len as usize]))
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
    }

    fn bytes(format: u32) -> Option<Vec<u8>> {
        let handle = unsafe { GetClipboardData(format) };
        if handle.is_null() {
            return None;
        }
        let len = unsafe { GlobalSize(handle) };
        if len == 0 || len > MAX_BYTES {
            return None;
        }
        let ptr = unsafe { GlobalLock(handle) };
        if ptr.is_null() {
            return None;
        }
        let data = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) }.to_vec();
        unsafe { GlobalUnlock(handle) };
        Some(data)
    }

    fn paths() -> Vec<PathBuf> {
        let drop = unsafe { GetClipboardData(CF_HDROP) };
        if drop.is_null() {
            return Vec::new();
        }
        let count = unsafe { DragQueryFileW(drop, u32::MAX, null_mut(), 0) };
        (0..count)
            .filter_map(|index| {
                let len = unsafe { DragQueryFileW(drop, index, null_mut(), 0) };
                let mut name = vec![0u16; len as usize + 1];
                let copied = unsafe { DragQueryFileW(drop, index, name.as_mut_ptr(), len + 1) };
                (copied > 0).then(|| PathBuf::from(OsString::from_wide(&name[..copied as usize])))
            })
            .collect()
    }

    fn open_clipboard_with_short_retry() -> bool {
        for wait_ms in [0u64, 15, 30, 60] {
            if wait_ms > 0 {
                std::thread::sleep(std::time::Duration::from_millis(wait_ms));
            }
            if unsafe { OpenClipboard(null_mut()) } != 0 {
                return true;
            }
        }
        false
    }

    pub fn read(policy: &PrivacyPolicyConfig) -> Result<Snapshot, String> {
        use unisync_platform_windows::cf_html::parse_cf_html;
        use unisync_platform_windows::media::{
            decode_and_normalize_captured_dib, decode_and_normalize_captured_image,
            select_capture_kind, text_preempts_image, trim_rtf_nul_padding, CaptureSelection,
        };

        if !open_clipboard_with_short_retry() {
            return Err("Another app is using the clipboard. Try again.".into());
        }
        let _clipboard = Clipboard;
        let seq_before = unsafe { GetClipboardSequenceNumber() };
        let owner_before = unsafe { GetClipboardOwner() };
        let source = source_name();
        // When attribution is unavailable, exclusions cannot be checked safely.
        if source.is_none()
            && (!policy.excluded_app_substrings.is_empty() || !policy.excluded_app_ids.is_empty())
        {
            return Err(
                "The clipboard source is unknown. Capture was skipped to respect ignored apps."
                    .into(),
            );
        }
        let mut probe = ClipboardProbe {
            platform: Some(PlatformKind::Windows),
            source_app_id: source.clone(),
            source_app_name: source,
            ..Default::default()
        };
        let mut formats = HashMap::new();
        let mut has_hdrop_format = false;
        let mut format = 0;
        loop {
            format = unsafe { EnumClipboardFormats(format) };
            if format == 0 {
                break;
            }
            if format == CF_HDROP {
                has_hdrop_format = true;
            }
            let mut name = [0u16; 256];
            let len =
                unsafe { GetClipboardFormatNameW(format, name.as_mut_ptr(), name.len() as i32) };
            if len > 0 {
                let raw_name = String::from_utf16_lossy(&name[..len as usize]);
                probe
                    .advertised_formats
                    .push(canonicalize_privacy_format_name(&raw_name));
                formats.insert(raw_name.to_ascii_lowercase(), format);
            }
        }
        if let Some(format) = lookup_format_ci(&formats, "CanIncludeInClipboardHistory") {
            probe.win_can_include_in_history = Some(
                bytes(format)
                    .and_then(|data| data.get(..4)?.try_into().ok().map(u32::from_le_bytes))
                    .unwrap_or(0),
            );
        }
        if !permitted(&probe, policy) {
            return Ok(Snapshot::default());
        }
        if has_hdrop_format {
            let raw_files = paths();
            let seq_after = unsafe { GetClipboardSequenceNumber() };
            let owner_after = unsafe { GetClipboardOwner() };
            if seq_after != seq_before && owner_after != owner_before {
                return Err("The clipboard changed. Try capturing again.".into());
            }
            if raw_files.is_empty() {
                return Err("The clipboard file is not ready yet. Try capturing again.".into());
            }
            let files = unisync_platform_windows::normalize_hdrop_paths(raw_files);
            return Ok(Snapshot {
                probe,
                files,
                win32_seq: Some(seq_after),
                ..Default::default()
            });
        }
        let registered = |name: &str| lookup_format_ci(&formats, name).and_then(bytes);

        // Read Text/HTML/RTF FIRST so Office/Word/Excel rich text never triggers delayed bitmap renders.
        let text = bytes(CF_UNICODETEXT).and_then(|data| {
            let units: Vec<_> = data
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_le_bytes(*b))
                .take_while(|n| *n != 0)
                .collect();
            if units.is_empty() {
                None
            } else {
                Some(String::from_utf16_lossy(&units))
            }
        });
        let html = registered("HTML Format").and_then(|data| parse_cf_html(&data));
        let rtf = registered("Rich Text Format").and_then(trim_rtf_nul_padding);

        // Only capture image if rich text does not already preempt image capture.
        let image = if text_preempts_image(text.as_deref(), html.as_deref(), rtf.is_some()) {
            None
        } else {
            ["PNG", "JFIF", "JPEG", "image/jpeg", "TIFF", "image/tiff"]
                .into_iter()
                .find_map(|name| {
                    let raw = registered(name)?;
                    decode_and_normalize_captured_image(&raw)
                })
                .or_else(|| {
                    bytes(CF_TIFF).and_then(|raw| decode_and_normalize_captured_image(&raw))
                })
                .or_else(|| {
                    [CF_DIBV5, CF_DIB].into_iter().find_map(|dib_fmt| {
                        let dib = bytes(dib_fmt)?;
                        decode_and_normalize_captured_dib(&dib)
                    })
                })
        };

        let seq_after = unsafe { GetClipboardSequenceNumber() };
        let owner_after = unsafe { GetClipboardOwner() };
        if seq_after != seq_before && owner_after != owner_before {
            return Err("The clipboard changed. Try capturing again.".into());
        }

        let selection = select_capture_kind(
            false,
            image.as_ref().map(|i| i.mime_type.as_str()),
            text.as_deref(),
            html.as_deref(),
            rtf.is_some(),
        );
        match selection {
            CaptureSelection::Image => Ok(Snapshot {
                probe,
                image: image.map(|img| (img.bytes, img.mime_type, img.width, img.height)),
                win32_seq: Some(seq_after),
                ..Default::default()
            }),
            CaptureSelection::RichText => Ok(Snapshot {
                probe,
                text,
                html,
                rtf,
                win32_seq: Some(seq_after),
                ..Default::default()
            }),
            _ => Ok(Snapshot {
                probe,
                win32_seq: Some(seq_after),
                ..Default::default()
            }),
        }
    }
}
#[cfg(windows)]
pub use win::read;

#[cfg(target_os = "linux")]
pub fn read(policy: &PrivacyPolicyConfig) -> Result<Snapshot, String> {
    let Some(snap) =
        unisync_platform_linux::read_clipboard_snapshot(policy).map_err(|e| e.to_string())?
    else {
        return Ok(Snapshot::default());
    };
    Ok(Snapshot {
        probe: snap.probe,
        text: snap.text,
        html: snap.html,
        rtf: snap.rtf,
        image: snap
            .image
            .map(|img| (img.bytes, img.mime_type, img.width, img.height)),
        files: snap.files,
    })
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn read(policy: &PrivacyPolicyConfig) -> Result<Snapshot, String> {
    if !policy.excluded_app_substrings.is_empty() || !policy.excluded_app_ids.is_empty() {
        return Err("Clipboard owners cannot be checked on this desktop. Capture was skipped to respect ignored apps.".into());
    }
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let (tool, targets, plain) = if wayland {
        (
            "wl-paste",
            vec!["--list-types"],
            vec!["--no-newline", "--type", "text"],
        )
    } else {
        (
            "xclip",
            vec!["-o", "-selection", "clipboard", "-t", "TARGETS"],
            vec!["-o", "-selection", "clipboard"],
        )
    };
    let run = |args: Vec<&str>| {
        let output = std::process::Command::new(tool)
            .args(args)
            .output()
            .map_err(|_| format!("Install {tool} to capture the clipboard"))?;
        Ok::<_, String>(output.status.success().then_some(output.stdout))
    };
    let Some(formats) = run(targets.clone())? else {
        return Ok(Snapshot::default());
    };
    let probe = ClipboardProbe {
        platform: Some(unisync_protocol::PlatformKind::Linux),
        advertised_formats: String::from_utf8_lossy(&formats)
            .lines()
            .map(str::to_owned)
            .collect(),
        ..Default::default()
    };
    if !permitted(&probe, policy) {
        return Ok(Snapshot::default());
    }
    let text = run(plain)?.map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    if run(targets)?.as_ref() != Some(&formats) {
        return Err("The clipboard changed. Try capturing again.".into());
    }
    Ok(Snapshot {
        probe,
        text,
        ..Default::default()
    })
}

#[cfg(target_os = "linux")]
#[allow(dead_code)]
pub async fn write_linux_text(text: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || unisync_platform_linux::write_clipboard_text(&text))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[cfg(all(test, windows))]
mod tests {
    use super::win::{canonicalize_privacy_format_name, lookup_format_ci};
    use std::collections::HashMap;

    #[test]
    fn windows_manual_capture_format_lookup_is_case_insensitive() {
        let mut formats = HashMap::new();
        formats.insert("canincludeinclipboardhistory".to_string(), 49501);
        formats.insert("html format".to_string(), 49502);
        formats.insert("png".to_string(), 49503);

        assert_eq!(
            lookup_format_ci(&formats, "CanIncludeInClipboardHistory"),
            Some(49501)
        );
        assert_eq!(lookup_format_ci(&formats, "HTML Format"), Some(49502));
        assert_eq!(lookup_format_ci(&formats, "PNG"), Some(49503));
        assert_eq!(
            canonicalize_privacy_format_name("excludeclipboardcontentfrommonitorprocessing"),
            "ExcludeClipboardContentFromMonitorProcessing"
        );
        assert_eq!(
            canonicalize_privacy_format_name("unisyncorigin"),
            unisync_core::ORIGIN_MARKER_WINDOWS
        );
    }
}
