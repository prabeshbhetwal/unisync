//! Native Linux platform bridge for UniSync.
//!
//! Supports both X11 (pure-Rust `x11rb` multi-MIME ICCCM selection owner & reader with `INCR`,
//! `WM_CLASS`/`_NET_WM_PID` owner attribution, and `application/x-unisync-origin`) and Wayland
//! (`wl-paste` / `wl-copy` via `zwlr_data_control` / `ext-data-control`, with automatic XWayland
//! fallback when a compositor lacks data-control), native XDG Open/Reveal (`FileManager1` +
//! `xdg-open`), local Tesseract OCR, `xdotool`/`wtype` paste simulation, and XDG `.desktop`
//! autostart management.

pub mod media;
pub mod state;
pub mod window;

pub use state::{
    classify_wayland_watch_stderr, clear_clipboard_if_matches_with,
    clipboard_text_matches_expected, effective_clipboard_backend, escape_xdg_desktop_exec,
    evaluate_remote_clipboard_policy, is_attachment_record, record_attachment_bytes,
    render_xdg_autostart_desktop_entry, resolve_xdg_autostart_dir,
    wayland_exclusion_blocks_capture, wayland_watch_proven_healthy, LinuxClipboardClearBackend,
    LinuxRemoteRevisionGuard, RemotePastePolicyDecision, WaylandWatchExitKind, WaylandWatchPolicy,
    X11CommandQueue, X11OwnerGenerationFence, X11OwnerToken,
};
pub use unisync_protocol::{ClipboardDownloadMode, ClipboardDownloadPolicy};
pub use window::{
    command_exists_in_path, detect_overlay_capabilities, detect_wayland_compositor,
    detect_wayland_compositor_from_env, parse_wm_class_property, resolve_overlay_capabilities_with,
    LinuxAutoPasteBackend, LinuxAutoPasteCapability, LinuxCursorAnchor, LinuxOverlayAnchorStrategy,
    LinuxOverlayCapabilities, LinuxWindowInfo, WaylandCompositor,
};

#[cfg(target_os = "linux")]
mod desktop;
#[cfg(target_os = "linux")]
mod secret_vault;
#[cfg(target_os = "linux")]
pub use secret_vault::{LinuxSecretProtection, LinuxSecretVault};
#[cfg(target_os = "linux")]
mod wayland_backend;
#[cfg(target_os = "linux")]
mod x11_backend;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum LinuxPlatformError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("no clipboard utility found (install wl-clipboard for Wayland or ensure X11 DISPLAY is reachable)")]
    NoClipboardBackend,
    #[error("Wayland compositor does not support data-control: {0}")]
    CompositorUnsupported(String),
    #[error("clipboard backend temporarily unavailable: {0}")]
    BackendUnavailable(String),
    #[error("The clipboard source is unknown. Capture was skipped to respect ignored apps.")]
    AttributionUnavailable,
    #[error("The clipboard changed while reading. Try capturing again.")]
    TornRead,
    #[error("The clipboard owner did not finish responding.")]
    ReadTimedOut,
    #[error("The clipboard selection is marked private.")]
    ProtectedSelection,
    #[error("invalid clipboard payload: {0}")]
    InvalidPayload(String),
    #[error("{0}")]
    ActionFailed(String),
    #[cfg(target_os = "linux")]
    #[error("engine error: {0}")]
    Engine(#[from] unisync_core::EngineError),
}

#[cfg(target_os = "linux")]
static WAYLAND_CAPTURE_UNKNOWN_SOURCE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Permit capture without app attribution on Wayland when the user opts in.
/// Clipboard privacy markers are still checked before any clipboard data is read.
#[cfg(target_os = "linux")]
pub fn set_wayland_capture_unknown_source(enabled: bool) {
    WAYLAND_CAPTURE_UNKNOWN_SOURCE.store(enabled, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(target_os = "linux")]
fn wayland_capture_unknown_source() -> bool {
    WAYLAND_CAPTURE_UNKNOWN_SOURCE.load(std::sync::atomic::Ordering::Relaxed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayBackend {
    Wayland,
    X11,
}

#[cfg(target_os = "linux")]
mod platform {
    use super::desktop;
    use super::media::{
        fingerprint_files, fingerprint_image, fingerprint_rich_text, fingerprint_text,
        format_gnome_copied_files, format_uri_list, prepare_linux_image_write,
        prepare_linux_text_write, CapturedLinuxImage, LinuxImageFormat, PreparedLinuxImageWrite,
        PreparedLinuxTextWrite,
    };
    use super::state::{
        abort_global_self_write, begin_global_self_write, begin_global_self_write_hashes,
        detect_display_backend_from_env, effective_clipboard_backend, global_self_write_tracker,
        is_attachment_record, LinuxMonitorState, LinuxRemoteRevisionGuard,
        LinuxSnapshotPollDecision, RemotePastePolicyDecision, WaylandWatchExitKind,
        WaylandWatchPolicy, NORMAL_POLL_INTERVAL,
    };
    use super::wayland_backend;
    use super::x11_backend;
    use super::{DisplayBackend, LinuxPlatformError};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
        m.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn read_unpoisoned<T>(rw: &RwLock<T>) -> RwLockReadGuard<'_, T> {
        rw.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write_unpoisoned<T>(rw: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
        rw.write().unwrap_or_else(|e| e.into_inner())
    }
    use tokio::sync::watch;
    use tokio::task::JoinHandle;
    use tracing::{debug, info, warn};
    use unisync_core::{
        ClipboardDownloadMode, ClipboardProbe, EngineEvent, PrivacyPolicyConfig,
        UniSyncEngine,
    };
    use unisync_desktop_clipboard::{
        AutomaticClipboardSync, ClipboardSyncEvents, ClipboardSyncSession,
    };
    use unisync_protocol::{HlcTimestamp, PasteRecord, PasteType};

    const MAX_TORN_READ_RETRIES: usize = 3;
    const TORN_READ_RETRY_DELAY: Duration = Duration::from_millis(25);

    fn seed_latest_local_hlc(engine: &UniSyncEngine, guard: &mut LinuxRemoteRevisionGuard) {
        if let Ok(Some(clock)) = engine.storage().latest_local_clipboard_copy(engine.device_id()) {
            guard.note_local_capture(clock);
        }
    }

    fn evaluate_engine_remote_policy(
        engine: &UniSyncEngine,
        record: &PasteRecord,
    ) -> RemotePastePolicyDecision {
        // Replicated OTP items are managed exclusively by the Desktop OTP worker's
        // eligibility-checked path (`auto_copy`, `work_safe`, suppression, expiry, Paste Stack).
        // Never write replicated OTP items from the generic passive `RemotePaste` applier.
        if record.otp_info.is_some() {
            return RemotePastePolicyDecision::HistoryOnly {
                reason: "otp_managed_by_desktop_worker",
            };
        }
        if is_attachment_record(record) {
            if engine.can_auto_download_clipboard(record) {
                RemotePastePolicyDecision::ApplyToClipboard
            } else {
                let reason = match engine.clipboard_download_policy().effective.mode {
                    ClipboardDownloadMode::Off => "policy_off",
                    ClipboardDownloadMode::TextOnly => "policy_text_only_forbids_attachments",
                    ClipboardDownloadMode::SizeLimit => "policy_attachment_exceeds_size_limit",
                };
                RemotePastePolicyDecision::HistoryOnly { reason }
            }
        } else if engine.clipboard_download_policy().effective.allows_text() {
            RemotePastePolicyDecision::ApplyToClipboard
        } else {
            RemotePastePolicyDecision::HistoryOnly {
                reason: "policy_off",
            }
        }
    }

    /// Probes the current Linux clipboard non-destructively (across Wayland live & X11 fallback)
    /// to detect any unpolled local user copy before applying a passive remote paste.
    async fn probe_live_clipboard_fingerprint(
        privacy_policy: &Arc<RwLock<PrivacyPolicyConfig>>,
        session: Arc<ClipboardSyncSession>,
    ) -> Result<Option<[u8; 32]>, LinuxPlatformError> {
        let privacy_policy = privacy_policy.clone();
        tokio::task::spawn_blocking(move || {
            if !session.is_active() {
                return Ok(None);
            }
            read_live_clipboard_fingerprint(&privacy_policy)
        })
        .await
        .map_err(|_| LinuxPlatformError::ActionFailed("clipboard read task failed".into()))?
    }

    fn read_live_clipboard_fingerprint(
        privacy_policy: &RwLock<PrivacyPolicyConfig>,
    ) -> Result<Option<[u8; 32]>, LinuxPlatformError> {
        let policy = read_unpoisoned(privacy_policy).clone();
        if !policy.capture_enabled {
            return Ok(None);
        }
        for attempt in 0..=MAX_TORN_READ_RETRIES {
            match read_clipboard_snapshot_for_capture(&policy) {
                Ok(snapshot) => return Ok(snapshot.and_then(|snap| snap.fingerprint())),
                Err(LinuxPlatformError::ReadTimedOut | LinuxPlatformError::TornRead)
                    if attempt < MAX_TORN_READ_RETRIES =>
                {
                    std::thread::sleep(TORN_READ_RETRY_DELAY);
                }
                Err(LinuxPlatformError::TornRead) => return Err(LinuxPlatformError::TornRead),
                Err(_) => return Ok(None),
            }
        }
        Ok(None)
    }

    /// Returns `true` when running on Wayland with per-app exclusions configured (where Wayland
    /// data-control cannot identify the source app, pausing Wayland clipboard capture).
    pub fn is_wayland_exclusion_limited(policy: &PrivacyPolicyConfig) -> bool {
        super::state::wayland_exclusion_blocks_capture(
            std::env::var_os("WAYLAND_DISPLAY").as_deref(),
            std::env::var_os("DISPLAY").as_deref(),
            &policy.excluded_app_ids,
            &policy.excluded_app_substrings,
        )
    }

    /// Complete multi-format Linux clipboard snapshot returned by X11/Wayland capture.
    #[derive(Debug, Clone, Default)]
    pub struct LinuxClipboardSnapshot {
        pub probe: ClipboardProbe,
        pub text: Option<String>,
        pub html: Option<String>,
        pub rtf: Option<Vec<u8>>,
        pub image: Option<CapturedLinuxImage>,
        pub files: Vec<PathBuf>,
    }

    impl LinuxClipboardSnapshot {
        pub fn fingerprint(&self) -> Option<[u8; 32]> {
            if !self.files.is_empty() {
                Some(fingerprint_files(&self.files))
            } else if let Some(img) = &self.image {
                Some(fingerprint_image(&img.bytes))
            } else if self.text.is_some() || self.html.is_some() || self.rtf.is_some() {
                Some(fingerprint_rich_text(
                    self.text.as_deref(),
                    self.html.as_deref(),
                    self.rtf.as_deref(),
                ))
            } else {
                None
            }
        }
    }

    static WAYLAND_UNSUPPORTED_DISPLAY: OnceLock<Mutex<Option<String>>> = OnceLock::new();

    fn current_wayland_display_name() -> Option<String> {
        std::env::var("WAYLAND_DISPLAY")
            .ok()
            .filter(|v| !v.is_empty())
    }

    fn is_wayland_data_control_marked_unsupported() -> bool {
        let Some(current) = current_wayland_display_name() else {
            return false;
        };
        let slot = WAYLAND_UNSUPPORTED_DISPLAY.get_or_init(|| Mutex::new(None));
        lock_unpoisoned(slot).as_deref() == Some(current.as_str())
    }

    fn mark_wayland_data_control_unsupported() {
        let Some(current) = current_wayland_display_name() else {
            return;
        };
        let slot = WAYLAND_UNSUPPORTED_DISPLAY.get_or_init(|| Mutex::new(None));
        *lock_unpoisoned(slot) = Some(current);
    }

    fn effective_clipboard_backend_live() -> DisplayBackend {
        effective_clipboard_backend(
            std::env::var_os("WAYLAND_DISPLAY").as_deref(),
            std::env::var_os("DISPLAY").as_deref(),
            is_wayland_data_control_marked_unsupported(),
        )
        .unwrap_or(DisplayBackend::X11)
    }

    pub fn detect_display_backend() -> DisplayBackend {
        detect_display_backend_from_env(
            std::env::var_os("WAYLAND_DISPLAY").as_deref(),
            std::env::var_os("DISPLAY").as_deref(),
        )
        .unwrap_or(DisplayBackend::X11)
    }

    fn has_x11_display() -> bool {
        std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
    }

    /// Reads a multi-format snapshot (Files, Images, HTML/RTF, UTF-8 Plain Text) from the Linux
    /// clipboard while respecting `policy` BEFORE reading payload bytes.
    pub fn read_clipboard_snapshot(
        policy: &PrivacyPolicyConfig,
    ) -> Result<Option<LinuxClipboardSnapshot>, LinuxPlatformError> {
        match read_clipboard_snapshot_for_capture(policy) {
            Err(LinuxPlatformError::ProtectedSelection) => Ok(None),
            result => result,
        }
    }

    fn read_clipboard_snapshot_for_capture(
        policy: &PrivacyPolicyConfig,
    ) -> Result<Option<LinuxClipboardSnapshot>, LinuxPlatformError> {
        match effective_clipboard_backend_live() {
            DisplayBackend::Wayland => match wayland_backend::read_wayland_snapshot(policy) {
                Ok(snap) => Ok(snap),
                Err(LinuxPlatformError::CompositorUnsupported(msg)) => {
                    mark_wayland_data_control_unsupported();
                    if has_x11_display() {
                        x11_backend::read_x11_snapshot(policy)
                    } else {
                        Err(LinuxPlatformError::CompositorUnsupported(msg))
                    }
                }
                Err(LinuxPlatformError::NoClipboardBackend) if has_x11_display() => {
                    x11_backend::read_x11_snapshot(policy)
                }
                Err(err) => Err(err),
            },
            DisplayBackend::X11 => x11_backend::read_x11_snapshot(policy),
        }
    }

    /// Reads current UTF-8 clipboard text using the active Wayland or X11 backend.
    pub fn read_clipboard_text() -> Result<Option<String>, LinuxPlatformError> {
        let policy = PrivacyPolicyConfig::default_enabled();
        Ok(read_clipboard_snapshot(&policy)?.and_then(|snap| snap.text))
    }

    enum OtpSource {
        Wayland(wayland_backend::OtpProvider),
        X11,
    }

    // Keep the actual backend used at write time, including XWayland fallback.
    // Never try a different backend after losing the original selection.
    struct OtpOwner(Option<(Option<u128>, [u8; 32], OtpSource)>);

    static OTP_OWNER: Mutex<OtpOwner> = Mutex::new(OtpOwner(None));

    impl super::state::LinuxClipboardClearBackend for OtpOwner {
        fn owned_otp_fingerprint(&self) -> Option<[u8; 32]> {
            self.0.as_ref().map(|(_, hash, _)| *hash)
        }

        fn release_otp_source(&mut self, expected: &str) -> Result<bool, LinuxPlatformError> {
            match self.0.take() {
                Some((_, _, OtpSource::Wayland(provider))) => provider.release(),
                Some((_, _, OtpSource::X11)) => x11_backend::clear_x11_if_matches(expected),
                None => Ok(false),
            }
        }
    }

    /// Release only the matching OTP source. Other clipboard writes are never probed.
    pub fn clear_clipboard_if_matches(expected: &str) -> Result<bool, LinuxPlatformError> {
        release_otp(None, expected)
    }

    pub fn clear_otp_item_if_matches(id: u128, expected: &str) -> Result<bool, LinuxPlatformError> {
        release_otp(Some(id), expected)
    }

    fn release_otp(id: Option<u128>, expected: &str) -> Result<bool, LinuxPlatformError> {
        let mut backend = lock_unpoisoned(&OTP_OWNER);
        if !matches!(backend.0.as_ref(), Some((owner_id, _, _)) if *owner_id == id) {
            return Ok(false);
        }
        super::state::clear_clipboard_if_matches_with(expected, &mut *backend)
    }

    /// Publish only the normalized code supplied by the desktop OTP bridge.
    pub fn write_otp_to_clipboard(code: &str) -> Result<(), LinuxPlatformError> {
        publish_otp(None, code)
    }

    pub fn write_otp_item_to_clipboard(id: u128, code: &str) -> Result<(), LinuxPlatformError> {
        publish_otp(Some(id), code)
    }

    fn publish_otp(id: Option<u128>, code: &str) -> Result<(), LinuxPlatformError> {
        let generation = begin_explicit_write();
        commit_explicit_write(generation, || publish_otp_current(id, code))
    }

    fn publish_otp_current(id: Option<u128>, code: &str) -> Result<(), LinuxPlatformError> {
        let code = code.trim();
        if code.is_empty() {
            return Err(LinuxPlatformError::InvalidPayload("empty OTP".into()));
        }
        let mut owner = lock_unpoisoned(&OTP_OWNER);
        let write_gen = begin_global_self_write(code);
        let write_x11 = || {
            let text = PreparedLinuxWrite::Text(PreparedLinuxTextWrite {
                plain: Some(code.to_owned()),
                html: None,
                rtf: None,
            });
            write_x11_prepared(&text, "unisync-otp").map(|()| OtpSource::X11)
        };
        let result = match effective_clipboard_backend_live() {
            DisplayBackend::X11 => write_x11(),
            DisplayBackend::Wayland => match wayland_backend::OtpProvider::start(code) {
                Ok(provider) => Ok(OtpSource::Wayland(provider)),
                Err(err @ LinuxPlatformError::CompositorUnsupported(_)) => {
                    mark_wayland_data_control_unsupported();
                    if has_x11_display() {
                        write_x11()
                    } else {
                        Err(err)
                    }
                }
                Err(LinuxPlatformError::NoClipboardBackend) if has_x11_display() => write_x11(),
                Err(err) => Err(err),
            },
        };
        match result {
            Ok(source) => {
                owner.0 = Some((id, fingerprint_text(code), source));
                Ok(())
            }
            Err(err) => {
                abort_global_self_write(write_gen);
                Err(err)
            }
        }
    }

    enum PreparedLinuxWrite {
        Files(Vec<PathBuf>, Option<unisync_desktop_clipboard::AutomaticStagedFiles>),
        Image(PreparedLinuxImageWrite),
        Text(PreparedLinuxTextWrite),
    }

    fn write_x11_prepared(
        prepared: &PreparedLinuxWrite,
        origin_tag: &str,
    ) -> Result<(), LinuxPlatformError> {
        let mut targets: Vec<(String, Vec<u8>)> = Vec::new();
        match prepared {
            PreparedLinuxWrite::Files(paths, _) => {
                targets.push(("text/uri-list".into(), format_uri_list(paths).into_bytes()));
                targets.push((
                    "x-special/gnome-copied-files".into(),
                    format_gnome_copied_files(paths).into_bytes(),
                ));
            }
            PreparedLinuxWrite::Image(img) => {
                targets.push((img.primary_mime.into(), img.primary_bytes.clone()));
                if img.source_format != LinuxImageFormat::Png {
                    targets.push(("image/png".into(), img.png_bytes.clone()));
                }
            }
            PreparedLinuxWrite::Text(txt) => {
                if let Some(plain) = &txt.plain {
                    let b = plain.as_bytes().to_vec();
                    targets.push(("UTF8_STRING".into(), b.clone()));
                    targets.push(("text/plain;charset=utf-8".into(), b.clone()));
                    targets.push(("text/plain".into(), b.clone()));
                    let latin1 = plain.chars().map(|ch| u8::try_from(u32::from(ch)).unwrap_or(b'?')).collect();
                    targets.push(("STRING".into(), latin1));
                    targets.push(("TEXT".into(), b));
                }
                if let Some(html) = &txt.html {
                    targets.push(("text/html".into(), html.as_bytes().to_vec()));
                }
                if let Some(rtf) = &txt.rtf {
                    targets.push(("text/rtf".into(), rtf.clone()));
                    targets.push(("application/rtf".into(), rtf.clone()));
                }
            }
        }
        if origin_tag == "unisync-otp" {
            targets.push((x11_backend::PASSWORD_HINT_TARGET.into(), b"secret".to_vec()));
        }
        x11_backend::write_x11_targets(targets, origin_tag.as_bytes().to_vec())
    }

    fn write_wayland_prepared(prepared: &PreparedLinuxWrite) -> Result<(), LinuxPlatformError> {
        match prepared {
            PreparedLinuxWrite::Files(paths, _) => wayland_backend::write_wayland_formats(vec![
                ("text/uri-list", format_uri_list(paths).into_bytes()),
                ("x-special/gnome-copied-files", format_gnome_copied_files(paths).into_bytes()),
            ]),
            PreparedLinuxWrite::Image(img) => {
                // `wl-copy` only advertises one MIME type at a time; prefer PNG for non-PNG/JPEG
                // sources (e.g. macOS TIFF / Windows BMP) so Wayland browsers & apps paste cleanly.
                match img.source_format {
                    LinuxImageFormat::Png | LinuxImageFormat::Jpeg => {
                        wayland_backend::write_wayland_mime(img.primary_mime, &img.primary_bytes)
                    }
                    LinuxImageFormat::Bmp | LinuxImageFormat::Tiff => {
                        wayland_backend::write_wayland_mime("image/png", &img.png_bytes)
                    }
                }
            }
            PreparedLinuxWrite::Text(txt) => {
                let mut formats = Vec::new();
                if let Some(plain) = &txt.plain {
                    formats.push(("text/plain;charset=utf-8", plain.as_bytes().to_vec()));
                }
                if let Some(html) = &txt.html {
                    formats.push(("text/html", html.as_bytes().to_vec()));
                }
                if let Some(rtf) = &txt.rtf {
                    formats.push(("text/rtf", rtf.clone()));
                    formats.push(("application/rtf", rtf.clone()));
                }
                wayland_backend::write_wayland_formats(formats)
            }
        }
    }

    fn fingerprints_for_prepared(prepared: &PreparedLinuxWrite) -> Vec<[u8; 32]> {
        match prepared {
            PreparedLinuxWrite::Files(paths, _) => vec![fingerprint_files(paths)],
            PreparedLinuxWrite::Image(img) => {
                let mut hashes = vec![fingerprint_image(&img.primary_bytes)];
                let png_hash = fingerprint_image(&img.png_bytes);
                if !hashes.contains(&png_hash) {
                    hashes.push(png_hash);
                }
                hashes
            }
            PreparedLinuxWrite::Text(txt) => {
                let mut hashes = vec![fingerprint_rich_text(
                    txt.plain.as_deref(),
                    txt.html.as_deref(),
                    txt.rtf.as_deref(),
                )];
                if let Some(plain) = &txt.plain {
                    let ph = fingerprint_text(plain);
                    if !hashes.contains(&ph) {
                        hashes.push(ph);
                    }
                }
                if let Some(html) = &txt.html {
                    for h in [
                        fingerprint_rich_text(Some(html), Some(html), None),
                        fingerprint_rich_text(None, Some(html), None),
                    ] {
                        if !hashes.contains(&h) {
                            hashes.push(h);
                        }
                    }
                }
                hashes
            }
        }
    }

    fn apply_prepared_write_blocking(
        prepared: &PreparedLinuxWrite,
        origin_tag: &str,
    ) -> Result<(), LinuxPlatformError> {
        let hashes = fingerprints_for_prepared(prepared);
        let write_gen = begin_global_self_write_hashes(hashes);

        let res = match effective_clipboard_backend_live() {
            DisplayBackend::Wayland => match write_wayland_prepared(prepared) {
                Ok(()) => Ok(()),
                Err(LinuxPlatformError::CompositorUnsupported(msg)) => {
                    mark_wayland_data_control_unsupported();
                    if has_x11_display() {
                        write_x11_prepared(prepared, origin_tag)
                    } else {
                        Err(LinuxPlatformError::CompositorUnsupported(msg))
                    }
                }
                Err(LinuxPlatformError::NoClipboardBackend) if has_x11_display() => {
                    write_x11_prepared(prepared, origin_tag)
                }
                Err(err) => Err(err),
            },
            DisplayBackend::X11 => write_x11_prepared(prepared, origin_tag),
        };

        if res.is_err() {
            abort_global_self_write(write_gen);
        }
        res
    }

    static CLIPBOARD_WRITE_GATE: Mutex<()> = Mutex::new(());
    static EXPLICIT_GENERATION: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);

    fn explicit_generation() -> u64 {
        EXPLICIT_GENERATION.load(std::sync::atomic::Ordering::Acquire)
    }

    fn begin_explicit_write() -> u64 {
        EXPLICIT_GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel).wrapping_add(1)
    }

    fn commit_explicit_write<T>(
        generation: u64,
        write: impl FnOnce() -> Result<T, LinuxPlatformError>,
    ) -> Result<T, LinuxPlatformError> {
        let _gate = lock_unpoisoned(&CLIPBOARD_WRITE_GATE);
        if generation != explicit_generation() {
            return Err(LinuxPlatformError::ActionFailed(
                "A newer clipboard copy superseded this request".into(),
            ));
        }
        write()
    }

    /// Writes UTF-8 text to the Linux clipboard (X11 or Wayland), suppressing self-echoes.
    pub fn write_clipboard_text(text: &str) -> Result<(), LinuxPlatformError> {
        let generation = begin_explicit_write();
        let prepared = PreparedLinuxWrite::Text(PreparedLinuxTextWrite {
            plain: Some(text.to_string()),
            html: None,
            rtf: None,
        });
        commit_explicit_write(generation, || apply_prepared_write_blocking(&prepared, "unisync-text"))
    }

    /// Writes raw image bytes (PNG/JPEG/BMP/TIFF) to the Linux clipboard, validating and
    /// preserving exact bytes BEFORE touching the OS clipboard.
    pub fn write_clipboard_image(
        bytes: &[u8],
        declared_mime: &str,
        origin_tag: &str,
    ) -> Result<(), LinuxPlatformError> {
        let generation = begin_explicit_write();
        let img = prepare_linux_image_write(bytes, declared_mime)
            .map_err(LinuxPlatformError::InvalidPayload)?;
        commit_explicit_write(generation, || {
            apply_prepared_write_blocking(&PreparedLinuxWrite::Image(img), origin_tag)
        })
    }

    /// Writes file paths (`text/uri-list` + `x-special/gnome-copied-files`) to the Linux clipboard.
    pub fn write_clipboard_files(
        paths: Vec<PathBuf>,
        origin_tag: &str,
    ) -> Result<(), LinuxPlatformError> {
        let generation = begin_explicit_write();
        if paths.is_empty() {
            return Err(LinuxPlatformError::InvalidPayload(
                "file list must not be empty".into(),
            ));
        }
        commit_explicit_write(generation, || {
            apply_prepared_write_blocking(&PreparedLinuxWrite::Files(paths, None), origin_tag)
        })
    }

    async fn prepare_record_write(
        engine: &Arc<UniSyncEngine>,
        staging_root: &Path,
        record: &PasteRecord,
        plain_text_only: bool,
        is_passive_remote: bool,
    ) -> Result<Option<PreparedLinuxWrite>, LinuxPlatformError> {
        if is_passive_remote && !evaluate_engine_remote_policy(engine, record).should_apply() {
            return Ok(None);
        }

        let file_image = UniSyncEngine::large_image_file(record);
        let record = file_image.as_ref().unwrap_or(record);
        if !plain_text_only && record.primary_type == PasteType::File {
            let _blob_ref = record
                .representations
                .iter()
                .find(|r| r.rep_type == PasteType::File)
                .and_then(|r| r.blob_ref.as_ref())
                .ok_or_else(|| {
                    LinuxPlatformError::InvalidPayload(format!(
                        "file record {} has no BlobRef",
                        record.id
                    ))
                })?;

            if is_passive_remote {
                let files = unisync_desktop_clipboard::stage_automatic_clipboard_files(
                    engine, record, staging_root,
                ).await?;
                return Ok(Some(PreparedLinuxWrite::Files(files.paths().to_vec(), Some(files))));
            }
            let staging_dir = staging_root.join(record.id.to_string());
            let paths = engine.stage_file_bundle(record, &staging_dir).await?;
            if paths.is_empty() {
                return Err(LinuxPlatformError::InvalidPayload(format!(
                    "file record {} produced no staged paths",
                    record.id
                )));
            }
            for p in &paths {
                engine.note_staged_remote_path(p);
            }
            return Ok(Some(PreparedLinuxWrite::Files(paths, None)));
        }

        if !plain_text_only && record.primary_type == PasteType::Image {
            let img_rep = record
                .representations
                .iter()
                .find(|r| r.rep_type == PasteType::Image)
                .ok_or_else(|| {
                    LinuxPlatformError::InvalidPayload(format!(
                        "image record {} missing image representation",
                        record.id
                    ))
                })?;

            let raw_bytes = if let Some(inline) = &img_rep.inline_data {
                inline.clone()
            } else if let Some(bref) = &img_rep.blob_ref {
                unisync_desktop_clipboard::load_clipboard_image_blob(
                    engine, record, bref, is_passive_remote,
                ).await?
            } else {
                return Err(LinuxPlatformError::InvalidPayload(format!(
                    "image record {} has neither inline_data nor blob_ref",
                    record.id
                )));
            };

            let mime = img_rep.mime_type.clone();
            let prepared = tokio::task::spawn_blocking(move || {
                prepare_linux_image_write(&raw_bytes, &mime)
            })
            .await
            .map_err(|e| LinuxPlatformError::ActionFailed(format!("image decode task failed: {e}")))?
            .map_err(LinuxPlatformError::InvalidPayload)?;
            return Ok(Some(PreparedLinuxWrite::Image(prepared)));
        }

        let needs_hydration = record.representations.iter().any(|rep| {
            matches!(
                rep.rep_type,
                PasteType::Text
                    | PasteType::Url
                    | PasteType::Color
                    | PasteType::Html
                    | PasteType::Rtf
            ) && rep.blob_ref.is_some()
                && !(plain_text_only && matches!(rep.rep_type, PasteType::Html | PasteType::Rtf))
        });
        let text_write = if needs_hydration {
            let hydrated =
                unisync_desktop_clipboard::hydrate_clipboard_text(engine, record, plain_text_only)
                    .await?;
            prepare_linux_text_write(&hydrated, plain_text_only)
                .map_err(LinuxPlatformError::InvalidPayload)?
        } else {
            prepare_linux_text_write(record, plain_text_only)
                .map_err(LinuxPlatformError::InvalidPayload)?
        };
        Ok(Some(PreparedLinuxWrite::Text(text_write)))
    }

    async fn read_snapshot_with_torn_retry(
        policy: PrivacyPolicyConfig,
        session: &Arc<ClipboardSyncSession>,
    ) -> Result<Option<LinuxClipboardSnapshot>, LinuxPlatformError> {
        for attempt in 0..=MAX_TORN_READ_RETRIES {
            let pol = policy.clone();
            let session = session.clone();
            let res = tokio::task::spawn_blocking(move || {
                if session.is_active() {
                    read_clipboard_snapshot_for_capture(&pol)
                } else {
                    Ok(None)
                }
            })
            .await
            .map_err(|e| {
                LinuxPlatformError::BackendUnavailable(format!("read task failed: {e}"))
            })?;
            match res {
                Err(
                    LinuxPlatformError::TornRead
                    | LinuxPlatformError::ReadTimedOut
                    | LinuxPlatformError::BackendUnavailable(_)
                    | LinuxPlatformError::Io(_),
                )
                    if attempt < MAX_TORN_READ_RETRIES =>
                {
                    tokio::time::sleep(TORN_READ_RETRY_DELAY).await;
                }
                other => return other,
            }
        }
        Err(LinuxPlatformError::TornRead)
    }

    async fn dispatch_snapshot_to_engine(
        engine: &Arc<UniSyncEngine>,
        revision_guard: &Arc<Mutex<LinuxRemoteRevisionGuard>>,
        snapshot: LinuxClipboardSnapshot,
    ) {
        let res = if !snapshot.files.is_empty() {
            engine
                .capture_local_files(snapshot.files, &snapshot.probe)
                .await
        } else if let Some(img) = snapshot.image {
            engine
                .capture_local_image(
                    img.bytes,
                    img.mime_type,
                    img.width,
                    img.height,
                    None,
                    &snapshot.probe,
                )
                .await
        } else if snapshot.text.is_some() || snapshot.html.is_some() || snapshot.rtf.is_some() {
            let plain = snapshot.text.unwrap_or_default();
            let mut html = snapshot.html;
            let mut rtf = snapshot.rtf;
            unisync_desktop_clipboard::fit_rich_text_to_capture_limit(&plain, &mut html, &mut rtf);
            engine
                .capture_local_text(plain, html, rtf, &snapshot.probe)
                .await
        } else {
            return;
        };

        match res {
            Ok(Some(captured)) => {
                lock_unpoisoned(revision_guard).note_local_capture(captured.updated_hlc);
            }
            Ok(None) => {}
            Err(e) => {
                debug!("linux capture skipped: {e}");
            }
        }
    }

    const EVENT_WATCH_POLL_INTERVAL: Duration = Duration::from_millis(80);

    async fn run_monitor_loop(
        engine: Arc<UniSyncEngine>,
        privacy_policy: Arc<RwLock<PrivacyPolicyConfig>>,
        revision_guard: Arc<Mutex<LinuxRemoteRevisionGuard>>,
        automatic_sync: Arc<AutomaticClipboardSync>,
        mut previous_session: Option<Arc<ClipboardSyncSession>>,
        mut shutdown_rx: watch::Receiver<bool>,
        mut initial_baseline: Option<watch::Sender<bool>>,
    ) {
        let mut monitor_state = LinuxMonitorState::new();
        let mut x11_watcher: Option<x11_backend::X11ChangeWatcher> = None;
        let mut wayland_watcher: Option<wayland_backend::WaylandChangeWatcher> = None;
        let mut wayland_watch_policy = WaylandWatchPolicy::new();
        let mut baseline_needed = true;
        let mut selection_changed = false;
        // Dispatch captured snapshots via a FIFO worker so slow network broadcasts to offline
        // circle peers (e.g. ~2s QUIC dial timeouts) never stall clipboard event monitoring.
        let (capture_tx, mut capture_rx) =
            tokio::sync::mpsc::channel::<(Arc<ClipboardSyncSession>, LinuxClipboardSnapshot)>(64);
        let capture_engine = engine.clone();
        let capture_guard = revision_guard.clone();
        let capture_worker = tokio::spawn(async move {
            while let Some((session, snapshot)) = capture_rx.recv().await {
                if session.is_active() {
                    dispatch_snapshot_to_engine(&capture_engine, &capture_guard, snapshot).await;
                }
            }
        });
        info!(
            "Linux clipboard monitor started (backend={:?})",
            detect_display_backend()
        );

        loop {
            if *shutdown_rx.borrow() {
                break;
            }

            let Some(session) = automatic_sync.session() else {
                x11_watcher = None;
                wayland_watcher = None;
                previous_session = None;
                tokio::select! {
                    _ = shutdown_rx.changed() => break,
                    _ = automatic_sync.wait_until_enabled() => continue,
                }
            };
            if previous_session
                .as_ref()
                .is_none_or(|previous| !Arc::ptr_eq(previous, &session))
            {
                previous_session = Some(session.clone());
                baseline_needed = true;
                selection_changed = false;
                x11_watcher = None;
                wayland_watcher = None;
            }
            let policy = read_unpoisoned(&privacy_policy).clone();
            if !policy.capture_enabled {
                tokio::select! {
                    _ = shutdown_rx.changed() => break,
                    _ = session.while_active(tokio::time::sleep(NORMAL_POLL_INTERVAL)) => continue,
                }
            }

            // Use event-driven change watchers on BOTH X11/XWayland (XFixes) and Wayland
            // (`wl-paste --watch`) so idle clipboards never spawn 4 Hz multi-format reads or
            // re-decode images continuously — including GNOME Wayland -> XWayland fallback.
            match effective_clipboard_backend_live() {
                DisplayBackend::X11 => {
                    wayland_watcher = None;
                    if x11_watcher.is_none() && monitor_state.is_available() {
                        x11_watcher = x11_backend::X11ChangeWatcher::try_connect();
                    }
                    if let Some(watcher) = x11_watcher.as_mut() {
                        match watcher.poll_changed() {
                            Ok((false, _)) if !baseline_needed => {
                                tokio::select! {
                                    _ = shutdown_rx.changed() => break,
                                    _ = session.while_active(tokio::time::sleep(EVENT_WATCH_POLL_INTERVAL)) => continue,
                                }
                            }
                            Ok((_, changed)) => selection_changed |= changed,
                            Err(_) => {
                                x11_watcher = None;
                            }
                        }
                    }
                }
                DisplayBackend::Wayland => {
                    x11_watcher = None;
                    let wayland_display = current_wayland_display_name();
                    if is_wayland_exclusion_limited(&policy) && !super::wayland_capture_unknown_source() {
                        wayland_watcher = None;
                    } else if wayland_watcher.is_none()
                        && monitor_state.is_available()
                        && wayland_watch_policy.can_start(wayland_display.as_deref(), Instant::now())
                    {
                        match wayland_backend::WaylandChangeWatcher::try_start() {
                            Ok(watcher) => {
                                wayland_watcher = Some(watcher);
                            }
                            Err(exit_kind) => {
                                wayland_watch_policy.record_exit(
                                    wayland_display.as_deref(),
                                    exit_kind,
                                    Instant::now(),
                                );
                            }
                        }
                    }
                    if let Some(watcher) = wayland_watcher.as_mut() {
                        match watcher.poll_changed() {
                            Ok((false, _)) if !baseline_needed => {
                                if watcher.is_proven_healthy() {
                                    wayland_watch_policy.record_healthy_event();
                                }
                                tokio::select! {
                                    _ = shutdown_rx.changed() => break,
                                    _ = session.while_active(tokio::time::sleep(EVENT_WATCH_POLL_INTERVAL)) => continue,
                                }
                            }
                            Ok((_, changed)) => {
                                selection_changed |= changed;
                                if watcher.is_proven_healthy() {
                                    wayland_watch_policy.record_healthy_event();
                                }
                            }
                            Err(exit_kind) => {
                                wayland_watcher = None;
                                if exit_kind == WaylandWatchExitKind::CompositorUnsupported {
                                    mark_wayland_data_control_unsupported();
                                }
                                let retry_in = wayland_watch_policy.record_exit(
                                    wayland_display.as_deref(),
                                    exit_kind,
                                    Instant::now(),
                                );
                                debug!(
                                    ?exit_kind,
                                    retry_ms = retry_in.map(|d| d.as_millis() as u64),
                                    "Wayland clipboard watcher exited; falling back"
                                );
                            }
                        }
                    }
                }
            }

            let Some(mut poll_res) = session
                .while_active(read_snapshot_with_torn_retry(policy, &session))
                .await
            else {
                continue;
            };
            if wayland_watcher.as_ref().is_some_and(|watcher| watcher.has_pending_change()) {
                poll_res = Err(LinuxPlatformError::TornRead);
            }
            let saw_torn_read = matches!(poll_res, Err(LinuxPlatformError::TornRead));
            if poll_res.is_ok() {
                lock_unpoisoned(&revision_guard).note_readable_selection();
                selection_changed = false;
            }
            if saw_torn_read {
                // Re-arm event watcher so a copy from a slow X11/Wayland app is retried instead of dropped!
                if let Some(w) = x11_watcher.as_mut() {
                    w.mark_pending();
                }
                if let Some(w) = wayland_watcher.as_mut() {
                    w.mark_pending();
                }
            }
            type PollSnapshotResult = Result<Option<(LinuxClipboardSnapshot, [u8; 32])>, String>;
            let (poll_input, err_reason): (PollSnapshotResult, Option<String>) = match poll_res {
                Ok(Some(snap)) => match snap.fingerprint() {
                    Some(hash) => (Ok(Some((snap, hash))), None),
                    None => (Ok(None), None),
                },
                Ok(None) => (Ok(None), None),
                Err(LinuxPlatformError::ProtectedSelection | LinuxPlatformError::AttributionUnavailable) => {
                    let now_ms = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis() as u64;
                    lock_unpoisoned(&revision_guard)
                        .note_ignored_selection(std::mem::take(&mut selection_changed), now_ms);
                    (Ok(None), None)
                }
                Err(LinuxPlatformError::TornRead) => (Ok(None), None),
                Err(e) => {
                    let msg = e.to_string();
                    (Err(msg.clone()), Some(msg))
                }
            };

            let decision = {
                let mut tracker = lock_unpoisoned(global_self_write_tracker());
                let input_ref: Result<Option<(LinuxClipboardSnapshot, [u8; 32])>, &str> =
                    match poll_input {
                        Ok(opt) => Ok(opt),
                        Err(ref msg) => Err(msg.as_str()),
                    };
                monitor_state.on_snapshot_poll_result(input_ref, &mut tracker)
            };

            let next_delay = match decision {
                LinuxSnapshotPollDecision::Capture {
                    payload,
                    recovered,
                    next_delay,
                } => {
                    if recovered {
                        info!("linux clipboard monitor recovered");
                    }
                    if let Some(hash) = payload.fingerprint() {
                        let mut guard = lock_unpoisoned(&revision_guard);
                        let previous_generation = guard.local_generation();
                        guard.note_local_snapshot_observed(hash);
                        if baseline_needed && previous_generation != guard.local_generation() {
                            let now_ms = SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_millis() as u64;
                            guard.note_ignored_local_change(now_ms);
                        }
                    }
                    if !baseline_needed && capture_tx.try_send((session.clone(), payload)).is_err()
                    {
                        warn!(
                            "linux clipboard capture queue full or closed; dropping new snapshot"
                        );
                    }
                    baseline_needed = false;
                    next_delay
                }
                LinuxSnapshotPollDecision::SuppressedSelfWrite {
                    recovered,
                    next_delay,
                } => {
                    baseline_needed = false;
                    if recovered {
                        info!("linux clipboard monitor recovered");
                    }
                    debug!("suppressed Linux clipboard self-write echo");
                    next_delay
                }
                LinuxSnapshotPollDecision::Skip {
                    recovered,
                    next_delay,
                } => {
                    if !saw_torn_read {
                        baseline_needed = false;
                    }
                    if recovered {
                        info!("linux clipboard monitor recovered");
                    }
                    next_delay
                }
                LinuxSnapshotPollDecision::Unavailable {
                    newly_unavailable,
                    next_delay,
                } => {
                    if newly_unavailable {
                        let reason = err_reason.unwrap_or_default();
                        warn!(
                            retry_ms = next_delay.as_millis() as u64,
                            "linux clipboard monitor temporarily unavailable ({reason}); will retry"
                        );
                    }
                    next_delay
                }
            };

            if let Some(initial_baseline) = initial_baseline.take_if(|_| !baseline_needed) {
                initial_baseline.send_replace(true);
            }
            let sleep_for = if (x11_watcher.is_some() || wayland_watcher.is_some())
                && monitor_state.is_available()
            {
                EVENT_WATCH_POLL_INTERVAL
            } else {
                next_delay
            };

            tokio::select! {
                _ = shutdown_rx.changed() => break,
                _ = session.while_active(tokio::time::sleep(sleep_for)) => {}
            }
        }
        drop(capture_tx);
        let _ = tokio::time::timeout(Duration::from_secs(2), capture_worker).await;
    }

    /// Ensures an in-flight passive remote prepare/stage task is aborted immediately if superseded
    /// by a newer remote paste or local clipboard copy, or when `run_remote_paste_applier` exits.
    struct AbortOnDrop(Option<JoinHandle<()>>);

    impl AbortOnDrop {
        fn is_running(&self) -> bool {
            self.0.as_ref().is_some_and(|handle| !handle.is_finished())
        }

        fn clear(&mut self) {
            if let Some(prev) = self.0.take() {
                prev.abort();
            }
        }

        fn set(&mut self, handle: JoinHandle<()>) {
            self.clear();
            self.0 = Some(handle);
        }
    }

    impl Drop for AbortOnDrop {
        fn drop(&mut self) {
            self.clear();
        }
    }

    async fn run_remote_paste_applier(
        engine: Arc<UniSyncEngine>,
        staging_root: PathBuf,
        privacy_policy: Arc<RwLock<PrivacyPolicyConfig>>,
        revision_guard: Arc<Mutex<LinuxRemoteRevisionGuard>>,
        mut events: ClipboardSyncEvents,
        mut shutdown_rx: watch::Receiver<bool>,
    ) {
        let mut active_prepare = AbortOnDrop(None);
        let mut in_flight_hlc: Option<HlcTimestamp> = None;

        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => break,
                ev = events.recv() => {
                    let Some((event, session)) = ev else { break };
                    match event {
                        EngineEvent::LocalPasteCaptured(local_rec) => {
                            lock_unpoisoned(&revision_guard)
                                .note_local_capture(local_rec.updated_hlc);
                            if active_prepare.is_running()
                                && in_flight_hlc.is_some_and(|pending_hlc| local_rec.updated_hlc > pending_hlc)
                            {
                                active_prepare.clear();
                                in_flight_hlc = None;
                            }
                        }
                        EngineEvent::RemotePasteReceived(record) => {
                            if !session.is_active() {
                                continue;
                            }
                            if active_prepare.is_running()
                                && in_flight_hlc.is_some_and(|pending_hlc| record.updated_hlc < pending_hlc)
                            {
                                debug!(
                                    item_id = %record.id,
                                    "skipped out-of-order older remote Linux paste while newer paste is preparing"
                                );
                                continue;
                            }

                            // 1. Receiving-device policy pre-check BEFORE spawning any probe or
                            //    remote image/file download.
                            if let RemotePastePolicyDecision::HistoryOnly { reason } =
                                evaluate_engine_remote_policy(&engine, &record)
                            {
                                debug!(
                                    item_id = %record.id,
                                    primary_type = ?record.primary_type,
                                    reason,
                                    "kept remote clipboard item in history only under current Linux policy"
                                );
                                continue;
                            }

                            // 2. Run fingerprint probe, remote blob/file preparation, and clipboard
                            //    write in a single latest-wins cancellable child task so heavy
                            //    downloads never stall `events.recv()`.
                            let prep_engine = engine.clone();
                            let prep_staging = staging_root.clone();
                            let prep_policy = privacy_policy.clone();
                            let prep_guard = revision_guard.clone();
                            let prep_hlc = record.updated_hlc;
                            let manual_baseline = explicit_generation();
                            let prep_task = tokio::spawn(async move {
                                let Some(Ok(live_hash_before)) = session
                                    .while_active(probe_live_clipboard_fingerprint(
                                        &prep_policy,
                                        session.clone(),
                                    ))
                                    .await
                                else {
                                    return;
                                };
                                let baseline_gen = match lock_unpoisoned(&prep_guard)
                                    .can_accept_remote_paste(live_hash_before, record.updated_hlc)
                                {
                                    Ok(baseline) => baseline,
                                    Err(reason) => {
                                        debug!(
                                            item_id = %record.id,
                                            reason,
                                            "skipped automatic Linux remote paste due to newer local clipboard revision"
                                        );
                                        return;
                                    }
                                };

                                let Some(write) = session
                                    .while_active(prepare_record_write(
                                        &prep_engine,
                                        &prep_staging,
                                        &record,
                                        false,
                                        true,
                                    ))
                                    .await
                                else {
                                    return;
                                };
                                match write {
                                    Ok(Some(prepared)) => {
                                        let written_hashes = fingerprints_for_prepared(&prepared);
                                        let origin = record.id.to_string();
                                        let commit_engine = prep_engine.clone();
                                        let commit_record = record.clone();
                                        let commit_policy = prep_policy.clone();
                                        let commit_guard = prep_guard.clone();
                                        let write_res = tokio::task::spawn_blocking(move || {
                                            if !session.is_active() {
                                                return Ok(());
                                            }
                                            let Ok(live_hash_commit) =
                                                read_live_clipboard_fingerprint(&commit_policy)
                                            else {
                                                return Ok(());
                                            };
                                            let _gate = lock_unpoisoned(&CLIPBOARD_WRITE_GATE);
                                            if manual_baseline != explicit_generation() {
                                                return Ok(());
                                            }
                                            session
                                                .commit(|| {
                                                    if !evaluate_engine_remote_policy(
                                                        &commit_engine,
                                                        &commit_record,
                                                    )
                                                    .should_apply()
                                                    {
                                                        debug!(
                                                            item_id = %commit_record.id,
                                                            "aborted Linux remote paste after policy changed"
                                                        );
                                                        return Ok(());
                                                    }
                                                    if let Err(reason) = lock_unpoisoned(&commit_guard)
                                                        .can_commit_remote_paste(
                                                            baseline_gen,
                                                            live_hash_commit,
                                                            commit_record.updated_hlc,
                                                        )
                                                    {
                                                        debug!(
                                                            item_id = %commit_record.id,
                                                            reason,
                                                            "aborted Linux remote paste due to newer local clipboard revision"
                                                        );
                                                        return Ok(());
                                                    }
                                                    apply_prepared_write_blocking(&prepared, &origin)?;
                                                    if let PreparedLinuxWrite::Files(_, Some(files)) = &prepared {
                                                        files.mark_published();
                                                    }
                                                    // Record materialization only AFTER the OS clipboard write succeeded.
                                                    commit_engine
                                                        .note_clipboard_materialized(&commit_record, false);
                                                    lock_unpoisoned(&commit_guard).note_self_write(
                                                        written_hashes,
                                                        Some(commit_record.updated_hlc),
                                                    );
                                                    Ok::<_, LinuxPlatformError>(())
                                                })
                                                .unwrap_or(Ok(()))
                                        })
                                        .await;
                                        match write_res {
                                            Ok(Ok(())) => {}
                                            Ok(Err(err)) => {
                                                warn!(
                                                    item_id = %record.id,
                                                    error = %err,
                                                    "failed applying remote paste to Linux clipboard"
                                                );
                                            }
                                            Err(join_err) => {
                                                warn!(
                                                    item_id = %record.id,
                                                    error = %join_err,
                                                    "Linux clipboard write task panicked"
                                                );
                                            }
                                        }
                                    }
                                    Ok(None) => {}
                                    Err(err) => {
                                        warn!(
                                            item_id = %record.id,
                                            error = %err,
                                            "failed preparing remote paste for Linux clipboard"
                                        );
                                    }
                                }
                            });
                            active_prepare.set(prep_task);
                            in_flight_hlc = Some(prep_hlc);
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    /// Native multi-format Linux clipboard monitor and outbound writer service.
    ///
    /// Mirrors `WindowsClipboardService` and `MacosClipboardService`:
    /// - Captures Files (`text/uri-list` / `x-special/gnome-copied-files`), Images
    ///   (PNG/JPEG/BMP/TIFF), HTML/RTF, and UTF-8 Plain Text/URLs/Code/Colors.
    /// - Applies incoming remote records asynchronously while enforcing receiving-device
    ///   download policy and local clipboard revision guards across Wayland and X11 fallback.
    /// - Eliminates echo loops via `application/x-unisync-origin` (X11), `SelfWriteTracker`
    ///   content fingerprints (X11 + Wayland), and `UniSyncEngine::note_clipboard_materialized`.
    pub struct LinuxClipboardService {
        engine: Arc<UniSyncEngine>,
        automatic_sync: Arc<AutomaticClipboardSync>,
        staging_root: PathBuf,
        privacy_policy: Arc<RwLock<PrivacyPolicyConfig>>,
        revision_guard: Arc<Mutex<LinuxRemoteRevisionGuard>>,
        shutdown_tx: watch::Sender<bool>,
        initial_baseline: watch::Receiver<bool>,
        _monitor_task: JoinHandle<()>,
        _applier_task: JoinHandle<()>,
    }

    impl LinuxClipboardService {
        pub fn start(
            engine: Arc<UniSyncEngine>,
            staging_root: PathBuf,
        ) -> Result<Self, LinuxPlatformError> {
            Self::start_with_policy(engine, staging_root, PrivacyPolicyConfig::default_enabled())
        }

        pub fn start_with_policy(
            engine: Arc<UniSyncEngine>,
            staging_root: PathBuf,
            initial_policy: PrivacyPolicyConfig,
        ) -> Result<Self, LinuxPlatformError> {
            Self::start_with_automatic_sync(engine, staging_root, initial_policy, true)
        }

        pub fn start_with_automatic_sync(
            engine: Arc<UniSyncEngine>,
            staging_root: PathBuf,
            initial_policy: PrivacyPolicyConfig,
            enabled: bool,
        ) -> Result<Self, LinuxPlatformError> {
            std::fs::create_dir_all(&staging_root)?;
            engine.register_staging_root(&staging_root);

            let privacy_policy = Arc::new(RwLock::new(initial_policy));
            let mut initial_guard = LinuxRemoteRevisionGuard::new();
            seed_latest_local_hlc(&engine, &mut initial_guard);
            let revision_guard = Arc::new(Mutex::new(initial_guard));
            let automatic_sync = Arc::new(AutomaticClipboardSync::new(engine.clone(), enabled));
            let (shutdown_tx, shutdown_rx) = watch::channel(false);
            let (baseline_tx, initial_baseline) = watch::channel(false);
            let monitor_task = tokio::spawn(run_monitor_loop(
                engine.clone(),
                privacy_policy.clone(),
                revision_guard.clone(),
                automatic_sync.clone(),
                automatic_sync.session(),
                shutdown_rx.clone(),
                Some(baseline_tx),
            ));
            let applier_task = tokio::spawn(run_remote_paste_applier(
                engine.clone(),
                staging_root.clone(),
                privacy_policy.clone(),
                revision_guard.clone(),
                automatic_sync.events(),
                shutdown_rx,
            ));

            Ok(Self {
                engine,
                automatic_sync,
                staging_root,
                privacy_policy,
                revision_guard,
                shutdown_tx,
                initial_baseline,
                _monitor_task: monitor_task,
                _applier_task: applier_task,
            })
        }

        pub fn set_automatic_sync(&self, enabled: bool) {
            self.automatic_sync.set_enabled(enabled, || {
                let mut guard = lock_unpoisoned(&self.revision_guard);
                seed_latest_local_hlc(&self.engine, &mut guard);
            });
        }

        /// Waits for the capture monitor's first baseline. Returns false if the monitor stops.
        pub async fn wait_for_initial_baseline(&self) -> bool {
            let mut baseline = self.initial_baseline.clone();
            let result = baseline.wait_for(|ready| *ready).await;
            result.is_ok()
        }

        /// Updates the monitor's live privacy policy (pause/resume & ignored apps).
        pub fn set_privacy_policy(&self, policy: PrivacyPolicyConfig) {
            *write_unpoisoned(&self.privacy_policy) = policy;
        }

        /// Fetches/stages and validates any payload BEFORE touching the OS clipboard, then
        /// writes the typed representations to X11/Wayland and awaits completion.
        /// Explicit manual action: never blocked by automatic download policy.
        pub async fn write_record_and_wait(
            &self,
            record: PasteRecord,
            plain_text_only: bool,
        ) -> Result<(), LinuxPlatformError> {
            let generation = begin_explicit_write();
            let prepared = prepare_record_write(
                &self.engine,
                &self.staging_root,
                &record,
                plain_text_only,
                false,
            )
            .await?
            .ok_or_else(|| {
                LinuxPlatformError::InvalidPayload("nothing writable in clipboard record".into())
            })?;

            let written_hashes = fingerprints_for_prepared(&prepared);
            let origin = record.id.to_string();
            let revision = self.revision_guard.clone();
            let res = tokio::task::spawn_blocking(move || {
                commit_explicit_write(generation, || {
                    apply_prepared_write_blocking(&prepared, &origin)?;
                    lock_unpoisoned(&revision).note_explicit_write(written_hashes, unisync_core::now_unix_ms());
                    Ok(())
                })
            })
            .await
            .map_err(|e| {
                LinuxPlatformError::ActionFailed(format!("clipboard write task failed: {e}"))
            })?;
            if res.is_ok() {
                // Record materialization only AFTER the OS clipboard write succeeded.
                self.engine
                    .note_clipboard_materialized(&record, plain_text_only);
            }
            res
        }

        pub fn staging_root(&self) -> &PathBuf {
            &self.staging_root
        }
    }

    impl Drop for LinuxClipboardService {
        fn drop(&mut self) {
            let _ = self.shutdown_tx.send(true);
        }
    }

    /// Spawns a resilient multi-format clipboard monitor task feeding changes into `UniSyncEngine`.
    pub fn spawn_linux_clipboard_monitor(engine: Arc<UniSyncEngine>) -> JoinHandle<()> {
        let (_tx, rx) = watch::channel(false);
        let policy = Arc::new(RwLock::new(PrivacyPolicyConfig::default_enabled()));
        let guard = Arc::new(Mutex::new(LinuxRemoteRevisionGuard::new()));
        let automatic_sync = Arc::new(AutomaticClipboardSync::new(engine.clone(), true));
        let initial_session = automatic_sync.session();
        tokio::spawn(async move {
            let _keep_tx = _tx;
            run_monitor_loop(engine, policy, guard, automatic_sync, initial_session, rx, None).await;
        })
    }

    pub use desktop::{
        open_path_in_os, open_url_in_os, recognize_text_from_image_bytes, set_autostart,
        simulate_paste_ctrl_v,
    };
}

#[cfg(target_os = "linux")]
pub use platform::{
    clear_clipboard_if_matches, clear_otp_item_if_matches, detect_display_backend,
    is_wayland_exclusion_limited, open_path_in_os, open_url_in_os, read_clipboard_snapshot,
    read_clipboard_text, recognize_text_from_image_bytes, set_autostart, simulate_paste_ctrl_v,
    spawn_linux_clipboard_monitor, write_clipboard_files, write_clipboard_image,
    write_clipboard_text, write_otp_item_to_clipboard, write_otp_to_clipboard,
    LinuxClipboardService, LinuxClipboardSnapshot,
};

#[cfg(target_os = "linux")]
pub use window::{
    configure_x11_overlay_window, get_linux_cursor_anchor, get_x11_active_window,
    get_x11_active_window_info, get_x11_cursor_pos, restore_x11_active_window,
};
