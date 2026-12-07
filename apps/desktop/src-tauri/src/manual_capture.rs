use std::path::PathBuf;
use unisync_core::{evaluate_capture_policy, CaptureDecision, ClipboardProbe, PrivacyPolicyConfig};

#[derive(Default)]
pub struct Snapshot {
    pub probe: ClipboardProbe,
    pub text: Option<String>,
    pub html: Option<String>,
    pub rtf: Option<Vec<u8>>,
    pub image: Option<(Vec<u8>, String, Option<u32>, Option<u32>)>,
    pub files: Vec<PathBuf>,
}

fn permitted(probe: &ClipboardProbe, policy: &PrivacyPolicyConfig) -> bool {
    !matches!(
        evaluate_capture_policy(probe, policy),
        CaptureDecision::Ignore { .. }
    )
}

#[cfg(target_os = "macos")]
pub fn read(policy: &PrivacyPolicyConfig) -> Result<Snapshot, String> {
    use unisync_platform_macos::clipboard::{probe_pasteboard, read_pasteboard_snapshot};
    let before = probe_pasteboard().map_err(|e| e.to_string())?;
    if before.torn_read || !permitted(&before.probe, policy) {
        return Ok(Snapshot::default());
    }
    let data = read_pasteboard_snapshot().map_err(|e| e.to_string())?;
    if data.torn_read || before.after_change_count != data.before_change_count {
        return Err("The clipboard changed. Try capturing again.".into());
    }
    Ok(Snapshot {
        probe: data.probe,
        text: data.plain_text,
        html: data.html,
        rtf: data.rtf,
        image: data
            .image
            .map(|image| (image.bytes, image.mime_type, image.width, image.height)),
        files: data.file_paths,
    })
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::{c_void, OsString};
    use std::os::windows::ffi::OsStringExt;
    use std::ptr::null_mut;
    use unisync_protocol::PlatformKind;

    type Handle = *mut c_void;
    const CF_UNICODETEXT: u32 = 13;
    const CF_HDROP: u32 = 15;
    const MAX_BYTES: usize = 64 * 1024 * 1024;

    #[link(name = "user32")]
    extern "system" {
        fn OpenClipboard(window: Handle) -> i32;
        fn CloseClipboard() -> i32;
        fn GetClipboardOwner() -> Handle;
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

    fn source_name() -> Option<String> {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(GetClipboardOwner(), &mut pid) };
        let process = unsafe { OpenProcess(0x1000, 0, pid) };
        if process.is_null() {
            return None;
        }
        let mut name = vec![0u16; 32768];
        let mut len = name.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &mut len) };
        unsafe { CloseHandle(process) };
        if ok == 0 {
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

    pub fn read(policy: &PrivacyPolicyConfig) -> Result<Snapshot, String> {
        if unsafe { OpenClipboard(null_mut()) } == 0 {
            return Err("Another app is using the clipboard. Try again.".into());
        }
        let _clipboard = Clipboard;
        let source = source_name();
        // When attribution is unavailable, exclusions cannot be checked safely.
        if source.is_none() && !policy.excluded_app_substrings.is_empty() {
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
        let mut formats = std::collections::HashMap::new();
        let mut format = 0;
        loop {
            format = unsafe { EnumClipboardFormats(format) };
            if format == 0 {
                break;
            }
            let mut name = [0u16; 256];
            let len =
                unsafe { GetClipboardFormatNameW(format, name.as_mut_ptr(), name.len() as i32) };
            if len > 0 {
                let name = String::from_utf16_lossy(&name[..len as usize]);
                probe.advertised_formats.push(name.clone());
                formats.insert(name, format);
            }
        }
        if let Some(format) = formats.get("CanIncludeInClipboardHistory") {
            probe.win_can_include_in_history = Some(
                bytes(*format)
                    .and_then(|data| data.get(..4)?.try_into().ok().map(u32::from_le_bytes))
                    .unwrap_or(0),
            );
        }
        if !permitted(&probe, policy) {
            return Ok(Snapshot::default());
        }
        let files = paths();
        if !files.is_empty() {
            return Ok(Snapshot {
                probe,
                files,
                ..Default::default()
            });
        }
        let registered = |name: &str| formats.get(name).and_then(|format| bytes(*format));
        if let Some(png) = registered("PNG") {
            let dimension = |start| {
                png.get(start..start + 4)?
                    .try_into()
                    .ok()
                    .map(u32::from_be_bytes)
            };
            let (width, height) = (dimension(16), dimension(20));
            return Ok(Snapshot {
                probe,
                image: Some((png, "image/png".into(), width, height)),
                ..Default::default()
            });
        }
        let text = bytes(CF_UNICODETEXT).map(|data| {
            let units: Vec<_> = data
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .take_while(|n| *n != 0)
                .collect();
            String::from_utf16_lossy(&units)
        });
        let html = registered("HTML Format").and_then(|data| {
            let header = String::from_utf8_lossy(&data);
            let offset = |key| {
                header
                    .lines()
                    .find_map(|line| line.strip_prefix(key)?.trim().parse::<usize>().ok())
            };
            let fragment = data.get(offset("StartFragment:")?..offset("EndFragment:")?)?;
            std::str::from_utf8(fragment).ok().map(str::to_owned)
        });
        let rtf = registered("Rich Text Format").map(|mut rtf| {
            if let Some(end) = rtf.iter().position(|byte| *byte == 0) {
                rtf.truncate(end);
            }
            rtf
        });
        Ok(Snapshot {
            probe,
            text,
            html,
            rtf,
            ..Default::default()
        })
    }
}
#[cfg(windows)]
pub use win::read;

#[cfg(not(any(windows, target_os = "macos")))]
pub fn read(policy: &PrivacyPolicyConfig) -> Result<Snapshot, String> {
    if !policy.excluded_app_substrings.is_empty() {
        return Err("Clipboard owners cannot be checked on this desktop. Capture was skipped to respect ignored apps.".into());
    }
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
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

#[cfg(not(any(windows, target_os = "macos")))]
pub async fn write_linux_text(text: String) -> Result<(), String> {
    use tokio::io::AsyncWriteExt;
    let mut command = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        tokio::process::Command::new("wl-copy")
    } else {
        let mut command = tokio::process::Command::new("xclip");
        command.args(["-i", "-selection", "clipboard"]);
        command
    };
    let mut child = command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("Clipboard utility unavailable: {e}"))?;
    let mut input = child
        .stdin
        .take()
        .ok_or("Clipboard utility input is unavailable")?;
    input
        .write_all(text.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    drop(input);
    if child.wait().await.map_err(|e| e.to_string())?.success() {
        Ok(())
    } else {
        Err("The clipboard utility could not copy this item".into())
    }
}
