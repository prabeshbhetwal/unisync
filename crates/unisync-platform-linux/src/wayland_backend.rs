//! Wayland clipboard reader & writer backed by `wl-paste` / `wl-copy`
//! (`zwlr_data_control` / `ext-data-control`), supporting multi-format capture
//! (Files, Images, HTML/RTF, UTF-8 Plain Text), privacy-first target inspection,
//! bounded subprocess timeouts, raw-byte image decode caching, and event-driven
//! `wl-paste --watch` monitoring.

use crate::media::{
    advertised_has_gnome_file_format, advertised_has_uri_list_format,
    decode_and_normalize_captured_image, decode_html_bytes, normalize_existing_linux_paths,
    parse_gnome_copied_files, parse_uri_list, resolve_linux_snapshot_disposition,
    text_preempts_linux_image, trim_rtf_nul_padding, CapturedLinuxImage, LinuxCaptureSelection,
    LinuxSnapshotDisposition,
};
use crate::state::{
    classify_backend_stderr, classify_wayland_watch_stderr, wayland_watch_proven_healthy,
    BackendFailureKind, WaylandWatchExitKind,
};
use crate::{LinuxClipboardSnapshot, LinuxPlatformError};
use std::io::{BufRead, BufReader, ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use unisync_core::{
    evaluate_capture_policy, CaptureDecision, ClipboardProbe, PrivacyPolicyConfig,
};
use unisync_protocol::PlatformKind;

const WL_SUBPROCESS_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_WL_READ_BYTES: usize = 64 * 1024 * 1024;

struct BoundedOutput {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn map_spawn_err(e: std::io::Error) -> LinuxPlatformError {
    if e.kind() == ErrorKind::NotFound {
        LinuxPlatformError::NoClipboardBackend
    } else {
        LinuxPlatformError::Io(e)
    }
}

fn open_unlinked_stderr_file() -> std::io::Result<std::fs::File> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir();
    for _ in 0..16 {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("unisync-wl-stderr-{}-{seq}.tmp", std::process::id()));
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => {
                // Unlink immediately while fd stays open: zero disk residue even on crash.
                let _ = std::fs::remove_file(&path);
                return Ok(file);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        ErrorKind::AlreadyExists,
        "failed to allocate unique temp file for wl-copy stderr",
    ))
}

fn run_wl_read_command(
    mut cmd: Command,
    timeout: Duration,
) -> Result<BoundedOutput, LinuxPlatformError> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(map_spawn_err)?;

    let stdout_handle = child.stdout.take().map(|stdout| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stdout
                .take((MAX_WL_READ_BYTES as u64).saturating_add(1))
                .read_to_end(&mut buf);
            buf
        })
    });

    let stderr_handle = child.stderr.take().map(|stderr| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr.take(64 * 1024).read_to_end(&mut buf);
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
                    return Err(LinuxPlatformError::BackendUnavailable(
                        "Wayland clipboard utility timed out".into(),
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    };

    let stdout = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    Ok(BoundedOutput {
        status,
        stdout,
        stderr,
    })
}

/// Runs `wl-copy` safely without blocking on inherited pipes from its forked selection daemon.
///
/// On success, `wl-copy` forks a long-lived background process that inherits `stdout`/`stderr`
/// until another app overwrites the clipboard; piping `stderr` would deadlock `read_to_end`.
/// Redirecting `stdout` to `/dev/null` and `stderr` to an immediately-unlinked `0600` temp file
/// lets successful writes return immediately while still capturing full `stderr` on failure
/// (e.g. GNOME Wayland reporting missing `zwlr_data_control`).
fn run_wl_copy_command(
    mut cmd: Command,
    stdin_payload: &[u8],
    timeout: Duration,
) -> Result<(ExitStatus, Vec<u8>), LinuxPlatformError> {
    let stderr_file = open_unlinked_stderr_file().ok();
    let stderr_stdio = stderr_file
        .as_ref()
        .and_then(|f| f.try_clone().ok())
        .map(Stdio::from)
        .unwrap_or_else(Stdio::null);

    if stdin_payload.is_empty() {
        cmd.stdin(Stdio::null());
    } else {
        cmd.stdin(Stdio::piped());
    }
    cmd.stdout(Stdio::null()).stderr(stderr_stdio);

    let mut child = cmd.spawn().map_err(map_spawn_err)?;

    let write_handle = if stdin_payload.is_empty() {
        None
    } else {
        child.stdin.take().map(|mut stdin| {
            let owned = stdin_payload.to_vec();
            std::thread::spawn(move || stdin.write_all(&owned))
        })
    };

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(h) = write_handle {
                        let _ = h.join();
                    }
                    return Err(LinuxPlatformError::BackendUnavailable(
                        "Wayland clipboard utility timed out".into(),
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    };

    // Wait for stdin writer; ignore BrokenPipe so wl-copy stderr (e.g.
    // "Compositor does not support the data-control protocol") is preserved and classified.
    if let Some(h) = write_handle {
        if let Ok(Err(err)) = h.join() {
            if err.kind() != ErrorKind::BrokenPipe && status.success() {
                return Err(LinuxPlatformError::Io(err));
            }
        }
    }

    let mut stderr = Vec::new();
    if !status.success() {
        if let Some(mut file) = stderr_file {
            if file.seek(SeekFrom::Start(0)).is_ok() {
                let _ = file.take(64 * 1024).read_to_end(&mut stderr);
            }
        }
    }

    Ok((status, stderr))
}

fn handle_wl_output(output: BoundedOutput) -> Result<Option<Vec<u8>>, LinuxPlatformError> {
    if output.stdout.len() > MAX_WL_READ_BYTES {
        return Ok(None);
    }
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
    let mut cmd = Command::new("wl-paste");
    cmd.arg("--list-types");
    let output = run_wl_read_command(cmd, WL_SUBPROCESS_TIMEOUT)?;
    if output.stdout.len() > MAX_WL_READ_BYTES {
        return Err(LinuxPlatformError::InvalidPayload(
            "Wayland format list exceeded the read limit".into(),
        ));
    }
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
    let output = run_wl_read_command(cmd, WL_SUBPROCESS_TIMEOUT)?;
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

type DecodedImageCache = Mutex<Option<([u8; 32], CapturedLinuxImage)>>;

/// Caches the most recently decoded Wayland image keyed by raw-byte BLAKE3 hash so fallback
/// polling never wastes CPU re-decoding the exact same multi-MB PNG/JPEG repeatedly.
fn decode_wayland_image_cached(bytes: &[u8]) -> Option<CapturedLinuxImage> {
    static CACHE: OnceLock<DecodedImageCache> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    let raw_hash = *blake3::hash(bytes).as_bytes();
    if let Ok(guard) = cache.lock() {
        if let Some((cached_hash, cached_img)) = guard.as_ref() {
            if *cached_hash == raw_hash {
                return Some(cached_img.clone());
            }
        }
    }
    let decoded = decode_and_normalize_captured_image(bytes)?;
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((raw_hash, decoded.clone()));
    }
    Some(decoded)
}

/// Event-driven Wayland change watcher backed by `wl-paste --watch printf "1\n"`.
/// Avoids 4 Hz subprocess polling on healthy wlroots/ext-data-control compositors and
/// classifies watcher exit stderr so transient reloads recover automatically while unsupported
/// compositors switch cleanly to XWayland.
pub struct WaylandChangeWatcher {
    child: Child,
    changed: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    observed_real_event: Arc<AtomicBool>,
    started_at: Instant,
    stderr_buf: Arc<Mutex<Vec<u8>>>,
    stderr_handle: Option<std::thread::JoinHandle<()>>,
    initial_pending: bool,
}

impl WaylandChangeWatcher {
    pub fn try_start() -> Result<Self, WaylandWatchExitKind> {
        let mut command = Command::new("wl-paste");
        bind_to_owner_thread(&mut command);
        let mut child = command
            .args(["--watch", "printf", "1\n"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| WaylandWatchExitKind::Transient)?;
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(WaylandWatchExitKind::Transient);
        };
        let stderr_pipe = child.stderr.take();
        let changed = Arc::new(AtomicBool::new(false));
        let alive = Arc::new(AtomicBool::new(true));
        let observed_real_event = Arc::new(AtomicBool::new(false));
        let started_at = Instant::now();
        let stderr_buf = Arc::new(Mutex::new(Vec::<u8>::new()));

        let stderr_handle = if let Some(stderr) = stderr_pipe {
            let err_capture = stderr_buf.clone();
            match std::thread::Builder::new()
                .name("unisync-wl-watch-err".into())
                .spawn(move || {
                    let mut buf = Vec::new();
                    let _ = stderr.take(4096).read_to_end(&mut buf);
                    *err_capture.lock().unwrap_or_else(|e| e.into_inner()) = buf;
                }) {
                Ok(h) => Some(h),
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(WaylandWatchExitKind::Transient);
                }
            }
        } else {
            None
        };

        let c_flag = changed.clone();
        let a_flag = alive.clone();
        let e_flag = observed_real_event.clone();
        if std::thread::Builder::new()
            .name("unisync-wl-watch".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            e_flag.store(true, Ordering::Release);
                            c_flag.store(true, Ordering::Release);
                        }
                    }
                }
                a_flag.store(false, Ordering::Release);
            })
            .is_err()
        {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(h) = stderr_handle {
                let _ = h.join();
            }
            return Err(WaylandWatchExitKind::Transient);
        }

        Ok(Self {
            child,
            changed,
            alive,
            observed_real_event,
            started_at,
            stderr_buf,
            stderr_handle,
            initial_pending: true,
        })
    }

    pub fn mark_pending(&mut self) {
        self.changed.store(true, Ordering::Release);
    }

    /// Returns `true` once `wl-paste --watch` has either delivered a real stdout change event
    /// or stayed alive for at least `WAYLAND_WATCH_MIN_RETRY_BACKOFF`.
    pub fn is_proven_healthy(&self) -> bool {
        wayland_watch_proven_healthy(
            self.observed_real_event.load(Ordering::Acquire),
            self.started_at.elapsed(),
        )
    }

    fn classify_exit(&self) -> WaylandWatchExitKind {
        let raw = self
            .stderr_buf
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let stderr = String::from_utf8_lossy(&raw);
        classify_wayland_watch_stderr(&stderr)
    }

    /// Returns `Ok(true)` if `wl-paste --watch` reported a clipboard change, `Ok(false)` if idle,
    /// or `Err(WaylandWatchExitKind)` if the watcher exited.
    pub fn poll_changed(&mut self) -> Result<bool, WaylandWatchExitKind> {
        if !self.alive.load(Ordering::Acquire) || matches!(self.child.try_wait(), Ok(Some(_))) {
            let wait_deadline = Instant::now() + Duration::from_millis(100);
            while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < wait_deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            if matches!(self.child.try_wait(), Ok(None)) {
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
            if let Some(h) = self.stderr_handle.take() {
                let _ = h.join();
            }
            return Err(self.classify_exit());
        }
        if self.initial_pending {
            self.initial_pending = false;
            return Ok(true);
        }
        Ok(self.changed.swap(false, Ordering::AcqRel))
    }

    pub(super) fn has_pending_change(&self) -> bool {
        self.changed.load(Ordering::Acquire)
    }
}

impl Drop for WaylandChangeWatcher {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(h) = self.stderr_handle.take() {
            let _ = h.join();
        }
    }
}

/// Reads a full multi-format snapshot from the Wayland clipboard via `wl-paste`.
///
/// Inspects `--list-types` and evaluates `evaluate_capture_policy` BEFORE reading payload bytes,
/// and reads Text/HTML/RTF before Images so LibreOffice/browser rich-text selections never pull
/// and discard multi-MB companion bitmaps.
pub fn read_wayland_snapshot(
    policy: &PrivacyPolicyConfig,
) -> Result<Option<LinuxClipboardSnapshot>, LinuxPlatformError> {
    if (!policy.excluded_app_substrings.is_empty() || !policy.excluded_app_ids.is_empty())
        && !crate::wayland_capture_unknown_source()
    {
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

    if let CaptureDecision::Ignore { reason } = evaluate_capture_policy(&probe, policy) {
        return if reason == "self_origin_marker" {
            Ok(None)
        } else {
            Err(LinuxPlatformError::ProtectedSelection)
        };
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

    // 2. Check HTML, RTF, and Plain Text FIRST so rich-text selections preempt unnecessary image reads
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

    // 3. Only read Image MIME targets if rich text didn't already preempt image capture
    let mut image = None;
    if !text_preempts_linux_image(plain_text.as_deref(), html.as_deref(), rtf.is_some()) {
        for candidate in [
            "image/png",
            "image/jpeg",
            "image/tiff",
            "image/bmp",
            "image/x-ms-bmp",
        ] {
            if let Some(mime) = find_mime(&advertised_formats, &[candidate]) {
                if let Some(bytes) = wl_read_type(mime, false)? {
                    if let Some(decoded) = decode_wayland_image_cached(&bytes) {
                        image = Some(decoded);
                        break;
                    }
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

/// A foreground wl-copy is itself the Wayland data source. Closing its connection
/// cannot clear a newer selection, even if the replacement offers identical bytes.
pub(super) struct OtpProvider {
    stop: std::sync::mpsc::Sender<()>,
    worker: std::thread::JoinHandle<Result<bool, LinuxPlatformError>>,
}

const SIGKILL: i32 = 9;
const OTP_MIME: &str = "text/plain;charset=utf-8";

// wl-copy advertises the supplied text MIME type alongside the standard text
// aliases. A fresh parameter identifies this publication without exposing the
// code in argv, or even reading data from the previous selection.
fn otp_offer_mime() -> std::io::Result<String> {
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(format!(
        "{OTP_MIME};unisync={:032x}",
        u128::from_ne_bytes(bytes)
    ))
}

fn otp_selection_matches(
    paste: &mut Command,
    offered_mime: &str,
    deadline: Instant,
) -> Result<bool, LinuxPlatformError> {
    let (reader, writer) = UnixStream::pair()?;
    reader.set_nonblocking(true)?;
    let spawned = paste.stdout(OwnedFd::from(writer)).spawn();
    paste.stdout(Stdio::null()); // close our writer before checking for EOF
    let mut probe = spawned.map_err(map_spawn_err)?;
    let result = (|| {
        const MAX_TYPES: usize = 64 * 1024;
        let mut output = reader.take(MAX_TYPES as u64 + 1);
        let mut bytes = Vec::new();
        while Instant::now() < deadline {
            let eof = match output.read_to_end(&mut bytes) {
                Ok(_) => true,
                Err(e) if e.kind() == ErrorKind::WouldBlock => false,
                Err(e) => return Err(LinuxPlatformError::Io(e)),
            };
            if bytes.len() > MAX_TYPES {
                return Ok(false);
            }
            if let Some(status) = probe.try_wait()? {
                if !status.success() || eof {
                    let types = String::from_utf8_lossy(&bytes);
                    return Ok(status.success()
                        && types.lines().any(|t| t == offered_mime)
                        && types.lines().any(|t| t == OTP_MIME || t == "text/plain"));
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(false)
    })();
    let _ = probe.kill();
    let _ = probe.wait();
    result
}

fn check_otp_provider(child: &mut Child, stderr: &UnixStream) -> Result<(), LinuxPlatformError> {
    let Some(status) = child.try_wait()? else {
        return Ok(());
    };
    // Classify locally. Never include utility output or clipboard data in errors.
    let mut raw = Vec::new();
    let _ = stderr.take(64 * 1024).read_to_end(&mut raw);
    if classify_backend_stderr(&String::from_utf8_lossy(&raw))
        == BackendFailureKind::CompositorUnsupported
    {
        return Err(LinuxPlatformError::CompositorUnsupported(
            "wl-copy does not support data-control on this compositor".into(),
        ));
    }
    Err(LinuxPlatformError::BackendUnavailable(format!(
        "wl-copy exited during startup: {status}"
    )))
}

impl OtpProvider {
    pub(super) fn start(code: &str) -> Result<Self, LinuxPlatformError> {
        static SUPPORTS_SENSITIVE: OnceLock<bool> = OnceLock::new();
        let supports_sensitive = SUPPORTS_SENSITIVE.get_or_init(|| {
            let mut help = Command::new("wl-copy");
            help.arg("--help");
            run_wl_read_command(help, WL_SUBPROCESS_TIMEOUT)
                .is_ok_and(|output| {
                    [&output.stdout, &output.stderr].iter().any(|bytes| {
                        bytes.windows(b"--sensitive".len()).any(|word| word == b"--sensitive")
                    })
                })
        });
        let mut copy = Command::new("wl-copy");
        if *supports_sensitive {
            copy.arg("--sensitive");
        }
        Self::start_with(
            copy,
            Command::new("wl-paste"),
            code,
            WL_SUBPROCESS_TIMEOUT,
        )
    }

    fn start_with(
        mut cmd: Command,
        mut paste: Command,
        code: &str,
        timeout: Duration,
    ) -> Result<Self, LinuxPlatformError> {
        // A single write to a fresh Linux pipe must fit within PIPE_BUF, even
        // when a broken utility never reads stdin. Never put the code in argv.
        if code.is_empty() || code.len() > 4096 {
            return Err(LinuxPlatformError::InvalidPayload(
                "invalid OTP length".into(),
            ));
        }
        let (ready, started) = std::sync::mpsc::sync_channel(0);
        let (stop, requests) = std::sync::mpsc::channel();
        let deadline = Instant::now() + timeout;
        let code = code.to_owned();
        let worker = std::thread::Builder::new()
            .name("unisync-wl-otp".into())
            .spawn(move || {
                let (stderr, writer) = UnixStream::pair()?;
                stderr.set_nonblocking(true)?;
                let offered_mime = otp_offer_mime()?;
                cmd.args(["--foreground", "--type", &offered_mime])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(OwnedFd::from(writer));
                paste
                    .arg("--list-types")
                    .stdin(Stdio::null())
                    .stderr(Stdio::null());
                bind_to_owner_thread(&mut cmd);
                bind_to_owner_thread(&mut paste);
                let mut child = cmd.spawn().map_err(map_spawn_err)?;
                drop(cmd);
                let result = (|| {
                    if Instant::now() >= deadline {
                        return Err(LinuxPlatformError::BackendUnavailable(
                            "wl-copy startup timed out".into(),
                        ));
                    }
                    let write = child
                        .stdin
                        .take()
                        .expect("piped stdin")
                        .write_all(code.as_bytes());
                    drop(code);
                    // Equal digits may be coming from an older provider. Wait for
                    // our offer and a compatible plain-text alias before pasting.
                    loop {
                        check_otp_provider(&mut child, &stderr)?;
                        let now = Instant::now();
                        if now >= deadline {
                            return Err(LinuxPlatformError::BackendUnavailable(
                                "wl-copy selection confirmation timed out".into(),
                            ));
                        }
                        let attempt = deadline.min(now + Duration::from_millis(250));
                        let matched = otp_selection_matches(&mut paste, &offered_mime, attempt);
                        check_otp_provider(&mut child, &stderr)?;
                        if matched? && Instant::now() < deadline {
                            write?;
                            break;
                        }
                        std::thread::sleep(
                            deadline
                                .saturating_duration_since(Instant::now())
                                .min(Duration::from_millis(25)),
                        );
                    }
                    if ready.send(()).is_ok() {
                        // Reap promptly on external ownership loss, including
                        // when expiry cleanup is disabled. Sender drop replaces
                        // the provider and follows the same stop path as expiry.
                        while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) =
                            requests.recv_timeout(Duration::from_secs(1))
                        {
                            if child.try_wait()?.is_some() {
                                return Ok(false);
                            }
                        }
                    }
                    if child.try_wait()?.is_some() {
                        return Ok(false);
                    }
                    child.kill()?;
                    Ok(child.wait()?.signal() == Some(SIGKILL))
                })();
                if result.is_err() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                result
            })?;
        let provider = Self { stop, worker };
        // Give the worker time to reap the probe and provider on deadline.
        match started.recv_timeout(timeout + Duration::from_millis(500)) {
            Ok(()) => Ok(provider),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                provider.release()?;
                Err(LinuxPlatformError::BackendUnavailable(
                    "wl-copy exited during startup".into(),
                ))
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err(
                LinuxPlatformError::BackendUnavailable("wl-copy startup timed out".into()),
            ),
        }
    }

    pub(super) fn release(self) -> Result<bool, LinuxPlatformError> {
        drop(self.stop);
        self.worker.join().map_err(|_| {
            LinuxPlatformError::BackendUnavailable("wl-copy owner thread failed".into())
        })?
    }
}

pub(super) fn write_wayland_formats(formats: Vec<(&str, Vec<u8>)>) -> Result<(), LinuxPlatformError> {
    use wl_clipboard_rs::copy::{Error, MimeSource, MimeType, Options, Source};

    if formats.is_empty() {
        return Err(LinuxPlatformError::InvalidPayload("no writable clipboard formats".into()));
    }
    // With no X11 fallback, keep the existing single-format option on compositors
    // where wl-copy can use a focused surface but data-control is unavailable.
    let legacy = if std::env::var_os("DISPLAY").is_none_or(|display| display.is_empty()) {
        formats.first().cloned()
    } else {
        None
    };
    let mut sources: Vec<_> = formats
        .into_iter()
        .map(|(mime, bytes)| MimeSource {
            mime_type: MimeType::Specific(mime.to_owned()),
            source: Source::Bytes(bytes.into_boxed_slice()),
        })
        .collect();
    sources.push(MimeSource {
        mime_type: MimeType::Specific(unisync_core::ORIGIN_MARKER_MIME.to_owned()),
        source: Source::Bytes(Box::from(&b"unisync"[..])),
    });
    match Options::new().copy_multi(sources) {
        Ok(()) => Ok(()),
        Err(error @ Error::MissingProtocol { .. }) => match legacy {
            Some((mime, bytes)) => write_wayland_mime(mime, &bytes),
            None => Err(LinuxPlatformError::CompositorUnsupported(error.to_string())),
        },
        Err(error) => Err(LinuxPlatformError::BackendUnavailable(error.to_string())),
    }
}

// Linux ties the death signal to the spawning *thread*. Keep that thread
// alive until the provider exits, including across tokio blocking-pool churn.
fn bind_to_owner_thread(cmd: &mut Command) {
    unsafe extern "C" {
        fn prctl(option: i32, ...) -> i32;
        fn getppid() -> i32;
    }
    const PR_SET_PDEATHSIG: i32 = 1;
    let parent = std::process::id();
    // SAFETY: Only direct system calls and allocation-free error construction
    // run between fork and exec. Check for parent death before prctl took effect.
    unsafe {
        cmd.pre_exec(move || {
            if prctl(PR_SET_PDEATHSIG, SIGKILL as usize, 0usize, 0usize, 0usize) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if getppid() as u32 != parent {
                return Err(ErrorKind::Interrupted.into());
            }
            Ok(())
        });
    }
}

fn copy_failure(mime: &str, status: ExitStatus, raw_stderr: &[u8]) -> LinuxPlatformError {
    let stderr = String::from_utf8_lossy(raw_stderr).trim().to_string();
    if classify_backend_stderr(&stderr) == BackendFailureKind::CompositorUnsupported {
        LinuxPlatformError::CompositorUnsupported(stderr)
    } else {
        LinuxPlatformError::BackendUnavailable(if stderr.is_empty() {
            format!("wl-copy --type {mime} exited with status {status}")
        } else {
            stderr
        })
    }
}

/// Writes exact bytes under a specific MIME type to the Wayland clipboard via `wl-copy`.
/// Captures stderr and handles `BrokenPipe` cleanly so compositors lacking `zwlr_data_control`
/// (e.g. GNOME Wayland) accurately return `CompositorUnsupported` and fall back to XWayland!
pub fn write_wayland_mime(mime: &str, data: &[u8]) -> Result<(), LinuxPlatformError> {
    let mut cmd = Command::new("wl-copy");
    cmd.args(["--type", mime]);
    let (status, raw_stderr) = run_wl_copy_command(cmd, data, WL_SUBPROCESS_TIMEOUT)?;
    if !status.success() {
        return Err(copy_failure(mime, status, &raw_stderr));
    }
    Ok(())
}

#[cfg(test)]
mod otp_tests {
    use super::*;

    // Fake providers never connect to a display or read a real clipboard.
    fn fake(script: &str) -> Command {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", script, "fake-wl-clipboard"]);
        cmd
    }

    fn start(copy: Command, paste: Command) -> Result<OtpProvider, LinuxPlatformError> {
        OtpProvider::start_with(copy, paste, "482910", WL_SUBPROCESS_TIMEOUT)
    }

    #[test]
    fn identical_old_digits_do_not_confirm_a_delayed_publication() {
        let dir = tempfile::tempdir().unwrap();
        let published = dir.path().join("published");
        let mut copy = fake(
            r#"[ "$(cat)" = 482910 ] || exit 1
            while [ ! -e "$PUBLISHED.probed" ]; do sleep 0.01; done
            echo "$3" > "$PUBLISHED"; exec sleep 15"#,
        );
        copy.env("PUBLISHED", &published);
        let mut paste = fake(
            r#"if [ "$1" != --list-types ]; then printf 482910; exit 0; fi
               echo text/plain
               if [ -e "$PUBLISHED" ]; then cat "$PUBLISHED"; else
                   echo 'text/plain;charset=utf-8;unisync=old'; : > "$PUBLISHED.probed"
               fi"#,
        );
        paste.env("PUBLISHED", &published);
        let source = start(copy, paste).unwrap();
        assert!(
            published.exists(),
            "acknowledged a different provider serving identical digits"
        );
        assert!(source.release().unwrap());
    }

    #[test]
    fn stalled_or_unsuccessful_publication_probe_fails_closed() {
        for probe in ["exec sleep 15", "printf 482910; exit 1", "printf 4829100"] {
            let before = Instant::now();
            let result = OtpProvider::start_with(
                fake("cat >/dev/null; exec sleep 15"),
                fake(probe),
                "482910",
                Duration::from_millis(300),
            );
            assert!(matches!(
                result,
                Err(LinuxPlatformError::BackendUnavailable(_))
            ));
            assert!(before.elapsed() < Duration::from_secs(3));
        }
    }

    #[test]
    fn delayed_rejection_during_a_probe_preserves_capability_without_utility_output() {
        let copy = fake(
            "cat >/dev/null; sleep 0.15; echo 'Compositor does not support data-control 482910' >&2; exit 1",
        );
        let result = start(copy, fake("sleep 0.2; printf 482910"));
        assert!(matches!(
            result,
            Err(LinuxPlatformError::CompositorUnsupported(msg)) if !msg.contains("482910")
        ));
    }

    fn published_provider() -> OtpProvider {
        let dir = tempfile::tempdir().unwrap();
        let published = dir.path().join("published");
        let mut cmd = fake(
            r#"[ "$#" = 3 ] && [ "$1" = --foreground ] && [ "$2" = --type ] &&
               [ "$(cat)" = 482910 ] || exit 1
               echo "$3" > "$PUBLISHED"; exec sleep 30"#,
        );
        cmd.env("PUBLISHED", &published);
        let mut probe = fake(r#"echo text/plain; cat "$PUBLISHED""#);
        probe.env("PUBLISHED", published);
        start(cmd, probe).unwrap()
    }

    #[test]
    fn release_targets_only_the_original_provider_even_for_identical_codes() {
        let original = published_provider();
        let newer = published_provider();
        assert!(original.release().unwrap());
        assert!(
            newer.release().unwrap(),
            "the newer source must still be alive"
        );
    }

    #[test]
    fn ownership_loss_reaps_the_provider_without_an_expiry_request() {
        let dir = tempfile::tempdir().unwrap();
        let published = dir.path().join("published");
        let mut copy = fake(
            r#"cat >/dev/null; echo "$3" > "$PUBLISHED"
               while [ -e "$PUBLISHED" ]; do sleep 0.01; done"#,
        );
        copy.env("PUBLISHED", &published);
        let mut probe = fake(r#"echo text/plain; cat "$PUBLISHED""#);
        probe.env("PUBLISHED", &published);
        let source = start(copy, probe).unwrap();
        // Simulate losing the selection only after startup is acknowledged.
        std::fs::remove_file(published).unwrap();
        let deadline = Instant::now() + WL_SUBPROCESS_TIMEOUT;
        while !source.worker.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(source.worker.is_finished());
        assert!(!source.release().unwrap());
    }

    #[test]
    fn failed_provider_startup_preserves_fallback_errors() {
        let unsupported = fake("echo 'Compositor does not support data-control' >&2; exit 1");
        assert!(matches!(
            start(unsupported, fake("exit 1")),
            Err(LinuxPlatformError::CompositorUnsupported(_))
        ));
        assert!(matches!(
            start(
                Command::new("/dev/does-not-exist-unisync-wl-copy"),
                fake("exit 1")
            ),
            Err(LinuxPlatformError::NoClipboardBackend)
        ));
        assert!(matches!(
            start(fake("exit 0"), fake("exit 1")),
            Err(LinuxPlatformError::BackendUnavailable(_))
        ));
    }
}
