//! Bounded, non-reentrant desktop host adapter for opt-in personal remote computer controls (PRO-86).
//!
//! # Concurrency & Security Invariants
//! - `RemoteHostControlDelegate::settings` and `RemoteHostControlDelegate::apply` execute
//!   synchronously on a blocking worker while `UniSyncEngine` holds `remote_control.host` and
//!   `circle.read()`.
//! - By construction, [`DesktopRemoteHostAdapter`] and [`TauriRemoteHostBackend`] NEVER store
//!   `Arc<UniSyncEngine>` or `Arc<AppState>` and NEVER call `refresh_tray`, making engine
//!   re-entry structurally impossible.
//! - Zero secrets, tokens, passphrases, MCP addresses/tokens, filesystem paths, plugin scripts,
//!   or raw clipboard contents ever appear in [`RemoteHostSettings`], [`LocalOnlyStatus`],
//!   emitted events, or returned errors.

use crate::hotkeys::{
    self, HotkeyPrefs, HotkeyPresetId, HotkeyRegistrationReport, TargetPlatform,
};
use crate::native_security;
use crate::v5_commands::dtos::{RemoteSettingsChangedEventDto, EVENT_REMOTE_SETTINGS_CHANGED};
use crate::{
    lock_unpoisoned, read_unpoisoned, write_desktop_prefs_to_dir, write_unpoisoned, DesktopPrefs,
    TrayHandles,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use tauri::{AppHandle, Emitter};
use tracing::warn;
use unisync_core::{
    RemoteHostChange, RemoteHostControlDelegate, RemoteHostError, RemoteHostSettings,
};
use unisync_protocol::{
    LocalOnlyCapability, LocalOnlyStatus, RemoteDisplaySession, RemoteHostPlatform,
};

const MAX_PLUGIN_APPROVALS_BYTES: u64 = 256 * 1024;
const EVENT_CHANGED: &str = "unisync://changed";

/// Returns the compile-time desktop host platform for remote-control diagnostics.
pub(crate) fn current_host_platform() -> RemoteHostPlatform {
    #[cfg(target_os = "macos")]
    {
        RemoteHostPlatform::Macos
    }
    #[cfg(windows)]
    {
        RemoteHostPlatform::Windows
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        RemoteHostPlatform::Linux
    }
}

/// Pure, cross-platform testable helper detecting the active display session.
///
/// - macOS and Windows always report [`RemoteDisplaySession::Native`].
/// - Linux prefers `XDG_SESSION_TYPE` (`wayland` / `x11`), falling back to `WAYLAND_DISPLAY`
///   before `DISPLAY` (so Wayland sessions with XWayland `DISPLAY` set still report `Wayland`),
///   and [`RemoteDisplaySession::Unknown`] when no session indicator is present.
pub(crate) fn detect_display_session(
    is_linux: bool,
    xdg_session_type: Option<&str>,
    wayland_display: Option<&str>,
    display: Option<&str>,
) -> RemoteDisplaySession {
    if !is_linux {
        return RemoteDisplaySession::Native;
    }
    if let Some(session) = xdg_session_type.map(str::trim).filter(|s| !s.is_empty()) {
        if session.eq_ignore_ascii_case("wayland") {
            return RemoteDisplaySession::Wayland;
        }
        if session.eq_ignore_ascii_case("x11") {
            return RemoteDisplaySession::X11;
        }
    }
    if wayland_display.is_some_and(|v| !v.trim().is_empty()) {
        return RemoteDisplaySession::Wayland;
    }
    if display.is_some_and(|v| !v.trim().is_empty()) {
        return RemoteDisplaySession::X11;
    }
    RemoteDisplaySession::Unknown
}

/// Detects the display session of the running desktop host.
pub(crate) fn current_display_session() -> RemoteDisplaySession {
    let is_linux = current_host_platform() == RemoteHostPlatform::Linux;
    if !is_linux {
        return detect_display_session(false, None, None, None);
    }
    let xdg = std::env::var("XDG_SESSION_TYPE").ok();
    let wayland = std::env::var("WAYLAND_DISPLAY").ok();
    let display = std::env::var("DISPLAY").ok();
    detect_display_session(true, xdg.as_deref(), wayland.as_deref(), display.as_deref())
}

#[derive(Deserialize)]
struct PluginApprovalsSummary {
    #[serde(default)]
    approved_versions: HashMap<String, String>,
}

/// Bounded, non-engine check returning whether at least one external script plugin approval is
/// recorded in `plugin_approvals.json`. Never reads plugin scripts and never exposes paths or IDs.
pub(crate) fn read_plugin_approval_indicator(approvals_path: &Path) -> Option<bool> {
    let meta = match std::fs::symlink_metadata(approvals_path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Some(false),
        Err(_) => return None,
    };
    if meta.file_type().is_symlink()
        || !meta.is_file()
        || meta.len() > MAX_PLUGIN_APPROVALS_BYTES
    {
        return None;
    }
    let file = File::open(approvals_path).ok()?;
    let mut bytes = Vec::with_capacity(meta.len().min(MAX_PLUGIN_APPROVALS_BYTES) as usize);
    file.take(MAX_PLUGIN_APPROVALS_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_PLUGIN_APPROVALS_BYTES {
        return None;
    }
    let parsed: PluginApprovalsSummary = serde_json::from_slice(&bytes).ok()?;
    Some(!parsed.approved_versions.is_empty())
}

/// Injectable OS/UI backend for [`DesktopRemoteHostAdapter`].
///
/// Implementations must remain strictly bounded and MUST NOT call back into `UniSyncEngine`.
pub(crate) trait RemoteHostBackend: Send + Sync {
    fn display_session(&self) -> RemoteDisplaySession;
    fn hotkey_target_platform(&self) -> TargetPlatform;
    fn apply_os_autostart(&self, enabled: bool) -> Result<(), String>;
    fn register_hotkeys(&self, prefs: &HotkeyPrefs) -> Result<HotkeyRegistrationReport, String>;
    fn apply_auto_sync(&self, enabled: bool);
    fn os_accessibility_status(&self) -> Option<bool>;
    fn os_permissions_status(&self) -> Option<bool>;
    fn mcp_running(&self) -> bool;
    fn script_plugin_approved(&self) -> Option<bool>;
    fn emit_settings_changed(&self, change: &'static str);
}

/// Live Tauri desktop host backend holding ONLY non-engine handles.
pub(crate) struct TauriRemoteHostBackend {
    app: AppHandle,
    approvals_path: PathBuf,
    mcp_running: Arc<AtomicBool>,
    tray_handles: Arc<Mutex<Option<TrayHandles>>>,
    auto_sync_tx: tokio::sync::mpsc::UnboundedSender<bool>,
}

impl TauriRemoteHostBackend {
    pub(crate) fn new(
        app: AppHandle,
        data_dir: &Path,
        mcp_running: Arc<AtomicBool>,
        tray_handles: Arc<Mutex<Option<TrayHandles>>>,
        auto_sync_tx: tokio::sync::mpsc::UnboundedSender<bool>,
    ) -> Self {
        Self {
            app,
            approvals_path: data_dir.join("plugin_approvals.json"),
            mcp_running,
            tray_handles,
            auto_sync_tx,
        }
    }
}

impl RemoteHostBackend for TauriRemoteHostBackend {
    fn display_session(&self) -> RemoteDisplaySession {
        current_display_session()
    }

    fn hotkey_target_platform(&self) -> TargetPlatform {
        TargetPlatform::current()
    }

    fn apply_os_autostart(&self, enabled: bool) -> Result<(), String> {
        crate::apply_os_autostart(enabled)
    }

    fn register_hotkeys(&self, prefs: &HotkeyPrefs) -> Result<HotkeyRegistrationReport, String> {
        hotkeys::register_hotkey_prefs(&self.app, prefs, crate::handle_hotkey_action)
    }

    fn apply_auto_sync(&self, enabled: bool) {
        // Update tray checkmark directly without calling `refresh_tray` or touching `UniSyncEngine`.
        if let Some(handles) = lock_unpoisoned(&self.tray_handles).as_ref() {
            let _ = handles.auto_sync_item.set_checked(enabled);
        }
        // Dispatch platform clipboard service update asynchronously outside engine locks.
        let _ = self.auto_sync_tx.send(enabled);
    }

    fn os_accessibility_status(&self) -> Option<bool> {
        #[cfg(target_os = "macos")]
        {
            Some(unisync_platform_macos::is_accessibility_trusted(false))
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    fn os_permissions_status(&self) -> Option<bool> {
        #[cfg(target_os = "macos")]
        {
            Some(unisync_platform_macos::is_accessibility_trusted(false))
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    fn mcp_running(&self) -> bool {
        self.mcp_running.load(Ordering::Acquire)
    }

    fn script_plugin_approved(&self) -> Option<bool> {
        read_plugin_approval_indicator(&self.approvals_path)
    }

    fn emit_settings_changed(&self, change: &'static str) {
        let _ = self.app.emit(
            EVENT_REMOTE_SETTINGS_CHANGED,
            RemoteSettingsChangedEventDto {
                change: change.to_string(),
            },
        );
        let _ = self.app.emit(EVENT_CHANGED, ());
    }
}

/// Desktop implementation of [`RemoteHostControlDelegate`].
///
/// Structurally holds ZERO `UniSyncEngine` or `AppState` references.
pub(crate) struct DesktopRemoteHostAdapter<B: RemoteHostBackend> {
    prefs: Arc<RwLock<DesktopPrefs>>,
    prefs_writer: Arc<Mutex<()>>,
    data_dir: PathBuf,
    hotkey_registered: Arc<AtomicBool>,
    backend: B,
}

impl<B: RemoteHostBackend> DesktopRemoteHostAdapter<B> {
    pub(crate) fn new(
        prefs: Arc<RwLock<DesktopPrefs>>,
        prefs_writer: Arc<Mutex<()>>,
        data_dir: PathBuf,
        hotkey_registered: Arc<AtomicBool>,
        backend: B,
    ) -> Self {
        Self {
            prefs,
            prefs_writer,
            data_dir,
            hotkey_registered,
            backend,
        }
    }

    fn apply_startup(&self, enabled: bool) -> Result<(), RemoteHostError> {
        let _writer = lock_unpoisoned(&self.prefs_writer);
        let prev_autostart = read_unpoisoned(&self.prefs).autostart;

        if self.backend.apply_os_autostart(enabled).is_err() {
            warn!("remote host declined startup change: OS autostart update failed");
            return Err(RemoteHostError::Declined);
        }

        let mut next_prefs = read_unpoisoned(&self.prefs).clone();
        next_prefs.autostart = enabled;

        if write_desktop_prefs_to_dir(&self.data_dir, &next_prefs).is_err() {
            warn!("remote host declined startup change: persisting desktop preferences failed");
            if prev_autostart != enabled {
                let _ = self.backend.apply_os_autostart(prev_autostart);
            }
            return Err(RemoteHostError::Declined);
        }

        {
            let mut guard = write_unpoisoned(&self.prefs);
            guard.autostart = enabled;
        }
        drop(_writer);

        self.backend.emit_settings_changed("startup");
        Ok(())
    }

    fn apply_hotkey_preset(&self, preset_name: &str) -> Result<(), RemoteHostError> {
        let available = HotkeyPresetId::available_ids();
        if !available.iter().any(|id| id == preset_name) {
            return Err(RemoteHostError::Declined);
        }
        let Some(preset_id) = HotkeyPresetId::parse_id(preset_name) else {
            return Err(RemoteHostError::Declined);
        };

        let _writer = lock_unpoisoned(&self.prefs_writer);
        let platform = self.backend.hotkey_target_platform();
        let prev_hotkeys = read_unpoisoned(&self.prefs).effective_hotkeys();

        let mut next_hotkeys = HotkeyPrefs::for_preset(preset_id, platform);
        next_hotkeys.main_window = prev_hotkeys.main_window.clone();
        next_hotkeys.bare_digits_fast_paste = prev_hotkeys.bare_digits_fast_paste;
        next_hotkeys.experimental_auto_pop = prev_hotkeys.experimental_auto_pop;

        if hotkeys::validate_hotkey_prefs_for_platform(&next_hotkeys, platform).is_err() {
            warn!(
                preset = preset_id.as_str(),
                "remote host declined hotkey preset: shortcut validation failed"
            );
            return Err(RemoteHostError::Declined);
        }

        let registration_ok = match self.backend.register_hotkeys(&next_hotkeys) {
            Ok(report) if report.failed.is_empty() => Ok(report.any_registered()),
            Ok(_) | Err(_) => Err(()),
        };
        let Ok(any_registered) = registration_ok else {
            let restored = self
                .backend
                .register_hotkeys(&prev_hotkeys)
                .map(|r| r.any_registered())
                .unwrap_or(false);
            self.hotkey_registered.store(restored, Ordering::Relaxed);
            warn!(
                preset = preset_id.as_str(),
                "remote host declined hotkey preset: global shortcut registration failed"
            );
            return Err(RemoteHostError::Declined);
        };

        let mut next_prefs = read_unpoisoned(&self.prefs).clone();
        next_prefs.hotkey = next_hotkeys.legacy_hotkey();
        next_prefs.hotkeys = Some(next_hotkeys.clone());

        if write_desktop_prefs_to_dir(&self.data_dir, &next_prefs).is_err() {
            let restored = self
                .backend
                .register_hotkeys(&prev_hotkeys)
                .map(|r| r.any_registered())
                .unwrap_or(false);
            self.hotkey_registered.store(restored, Ordering::Relaxed);
            warn!(
                preset = preset_id.as_str(),
                "remote host declined hotkey preset: persisting desktop preferences failed"
            );
            return Err(RemoteHostError::Declined);
        }

        {
            let mut guard = write_unpoisoned(&self.prefs);
            guard.hotkey = next_hotkeys.legacy_hotkey();
            guard.hotkeys = Some(next_hotkeys);
        }
        self.hotkey_registered
            .store(any_registered, Ordering::Relaxed);
        drop(_writer);

        self.backend.emit_settings_changed("hotkey_preset");
        Ok(())
    }

    fn apply_auto_sync(&self, enabled: bool) -> Result<(), RemoteHostError> {
        let _writer = lock_unpoisoned(&self.prefs_writer);
        let mut next_prefs = read_unpoisoned(&self.prefs).clone();
        next_prefs.automatic_clipboard_sync = enabled;

        if write_desktop_prefs_to_dir(&self.data_dir, &next_prefs).is_err() {
            warn!("remote host declined auto-sync change: persisting desktop preferences failed");
            return Err(RemoteHostError::Declined);
        }

        {
            let mut guard = write_unpoisoned(&self.prefs);
            guard.automatic_clipboard_sync = enabled;
        }
        drop(_writer);

        self.backend.apply_auto_sync(enabled);
        self.backend.emit_settings_changed("auto_sync");
        Ok(())
    }
}

impl<B: RemoteHostBackend> RemoteHostControlDelegate for DesktopRemoteHostAdapter<B> {
    fn settings(&self) -> RemoteHostSettings {
        let prefs = read_unpoisoned(&self.prefs).clone();
        let effective_hotkeys = prefs.effective_hotkeys();
        let mcp_enabled_or_running = prefs.mcp_enabled || self.backend.mcp_running();
        let quick_save_configured = prefs
            .download_dir
            .as_deref()
            .map(str::trim)
            .is_some_and(|path| !path.is_empty() && !native_security::is_unc_or_scheme_path(path));

        RemoteHostSettings {
            display_session: self.backend.display_session(),
            startup_enabled: Some(prefs.autostart),
            hotkey_preset: Some(effective_hotkeys.preset.as_str().to_string()),
            available_hotkey_presets: HotkeyPresetId::available_ids(),
            auto_sync: Some(prefs.automatic_clipboard_sync),
            local_only_statuses: vec![
                LocalOnlyStatus {
                    capability: LocalOnlyCapability::OsAccessibility,
                    enabled: self.backend.os_accessibility_status(),
                },
                LocalOnlyStatus {
                    capability: LocalOnlyCapability::McpServerAuth,
                    enabled: Some(mcp_enabled_or_running),
                },
                LocalOnlyStatus {
                    capability: LocalOnlyCapability::ScriptPluginApproval,
                    enabled: self.backend.script_plugin_approved(),
                },
                LocalOnlyStatus {
                    capability: LocalOnlyCapability::QuickSaveFolder,
                    enabled: Some(quick_save_configured),
                },
                LocalOnlyStatus {
                    capability: LocalOnlyCapability::BackupPassphrase,
                    // Backup passphrases are never persisted on disk (transient per export/import).
                    enabled: Some(false),
                },
                LocalOnlyStatus {
                    capability: LocalOnlyCapability::OsPermissions,
                    enabled: self.backend.os_permissions_status(),
                },
            ],
        }
    }

    fn apply(&self, change: RemoteHostChange) -> Result<(), RemoteHostError> {
        match change {
            RemoteHostChange::Startup(enabled) => self.apply_startup(enabled),
            RemoteHostChange::HotkeyPreset(preset_name) => self.apply_hotkey_preset(&preset_name),
            RemoteHostChange::AutoSync(enabled) => self.apply_auto_sync(enabled),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkeys::HotkeyAction;
    use std::collections::HashSet;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use unisync_core::{CreateTeamCircleParams, EngineConfig, UniSyncEngine};
    use unisync_protocol::{
        PairingMode, PlatformKind, RemoteControlAction, RemoteControlResultStatus,
        RemoteControlScope, RemoteHostSnapshot,
    };

    #[derive(Clone)]
    struct MockBackendState {
        display_session: RemoteDisplaySession,
        target_platform: TargetPlatform,
        fail_autostart: bool,
        fail_hotkey_preset: Option<HotkeyPresetId>,
        fail_hotkey_partial: bool,
        os_accessibility: Option<bool>,
        os_permissions: Option<bool>,
        mcp_running: bool,
        script_plugin_approved: Option<bool>,
        autostart_calls: Vec<bool>,
        registered_hotkeys: Vec<HotkeyPrefs>,
        auto_sync_calls: Vec<bool>,
        emitted_events: Vec<&'static str>,
    }

    impl Default for MockBackendState {
        fn default() -> Self {
            Self {
                display_session: RemoteDisplaySession::Native,
                target_platform: TargetPlatform::Windows,
                fail_autostart: false,
                fail_hotkey_preset: None,
                fail_hotkey_partial: false,
                os_accessibility: None,
                os_permissions: None,
                mcp_running: false,
                script_plugin_approved: Some(false),
                autostart_calls: Vec::new(),
                registered_hotkeys: Vec::new(),
                auto_sync_calls: Vec::new(),
                emitted_events: Vec::new(),
            }
        }
    }

    #[derive(Clone, Default)]
    struct MockBackend {
        state: Arc<Mutex<MockBackendState>>,
    }

    impl RemoteHostBackend for MockBackend {
        fn display_session(&self) -> RemoteDisplaySession {
            lock_unpoisoned(&self.state).display_session
        }

        fn hotkey_target_platform(&self) -> TargetPlatform {
            lock_unpoisoned(&self.state).target_platform
        }

        fn apply_os_autostart(&self, enabled: bool) -> Result<(), String> {
            let mut st = lock_unpoisoned(&self.state);
            st.autostart_calls.push(enabled);
            if st.fail_autostart {
                Err("simulated autostart failure".into())
            } else {
                Ok(())
            }
        }

        fn register_hotkeys(
            &self,
            prefs: &HotkeyPrefs,
        ) -> Result<HotkeyRegistrationReport, String> {
            let mut st = lock_unpoisoned(&self.state);
            st.registered_hotkeys.push(prefs.clone());
            if st.fail_hotkey_preset == Some(prefs.preset) {
                if st.fail_hotkey_partial {
                    return Ok(HotkeyRegistrationReport {
                        registered: vec![HotkeyAction::CopiedStack],
                        failed: vec![(
                            HotkeyAction::QuickShelf,
                            "simulated OS shortcut conflict".into(),
                        )],
                    });
                }
                return Err("simulated shortcut registration failure".into());
            }
            Ok(HotkeyRegistrationReport {
                registered: prefs.bindings().into_iter().map(|(a, _)| a).collect(),
                failed: Vec::new(),
            })
        }

        fn apply_auto_sync(&self, enabled: bool) {
            lock_unpoisoned(&self.state).auto_sync_calls.push(enabled);
        }

        fn os_accessibility_status(&self) -> Option<bool> {
            lock_unpoisoned(&self.state).os_accessibility
        }

        fn os_permissions_status(&self) -> Option<bool> {
            lock_unpoisoned(&self.state).os_permissions
        }

        fn mcp_running(&self) -> bool {
            lock_unpoisoned(&self.state).mcp_running
        }

        fn script_plugin_approved(&self) -> Option<bool> {
            lock_unpoisoned(&self.state).script_plugin_approved
        }

        fn emit_settings_changed(&self, change: &'static str) {
            lock_unpoisoned(&self.state).emitted_events.push(change);
        }
    }

    fn make_adapter(
        dir: &Path,
        prefs: DesktopPrefs,
        backend: MockBackend,
    ) -> (
        DesktopRemoteHostAdapter<MockBackend>,
        Arc<RwLock<DesktopPrefs>>,
        Arc<AtomicBool>,
    ) {
        let prefs_arc = Arc::new(RwLock::new(prefs));
        let hotkey_registered = Arc::new(AtomicBool::new(true));
        let adapter = DesktopRemoteHostAdapter::new(
            Arc::clone(&prefs_arc),
            Arc::new(Mutex::new(())),
            dir.to_path_buf(),
            Arc::clone(&hotkey_registered),
            backend,
        );
        (adapter, prefs_arc, hotkey_registered)
    }

    fn read_persisted_prefs(dir: &Path) -> DesktopPrefs {
        let raw = std::fs::read_to_string(dir.join("desktop_prefs.json"))
            .expect("read desktop_prefs.json");
        serde_json::from_str(&raw).expect("parse desktop_prefs.json")
    }

    #[test]
    fn detect_display_session_covers_native_wayland_x11_and_unknown() {
        // macOS and Windows always report Native even if Linux env vars are set.
        assert_eq!(
            detect_display_session(false, Some("wayland"), Some("wayland-0"), Some(":0")),
            RemoteDisplaySession::Native
        );
        assert_eq!(
            detect_display_session(false, None, None, None),
            RemoteDisplaySession::Native
        );

        // Linux: XDG_SESSION_TYPE takes precedence (case-insensitive, trimmed).
        assert_eq!(
            detect_display_session(true, Some("wayland"), None, Some(":0")),
            RemoteDisplaySession::Wayland
        );
        assert_eq!(
            detect_display_session(true, Some(" WAYLAND "), None, Some(":0")),
            RemoteDisplaySession::Wayland
        );
        assert_eq!(
            detect_display_session(true, Some("x11"), Some("wayland-0"), Some(":0")),
            RemoteDisplaySession::X11
        );
        assert_eq!(
            detect_display_session(true, Some("X11"), None, None),
            RemoteDisplaySession::X11
        );

        // Linux fallback: WAYLAND_DISPLAY beats DISPLAY (XWayland sets both).
        assert_eq!(
            detect_display_session(true, None, Some("wayland-0"), Some(":0")),
            RemoteDisplaySession::Wayland
        );
        assert_eq!(
            detect_display_session(true, Some("tty"), Some("wayland-1"), Some(":0")),
            RemoteDisplaySession::Wayland
        );
        assert_eq!(
            detect_display_session(true, None, Some("  "), Some(":0")),
            RemoteDisplaySession::X11
        );
        assert_eq!(
            detect_display_session(true, Some(""), None, Some(":1")),
            RemoteDisplaySession::X11
        );
        assert_eq!(
            detect_display_session(true, None, None, None),
            RemoteDisplaySession::Unknown
        );
        assert_eq!(
            detect_display_session(true, Some("tty"), Some(""), Some("")),
            RemoteDisplaySession::Unknown
        );

        // Host platform matches compile target.
        let platform = current_host_platform();
        if cfg!(target_os = "macos") {
            assert_eq!(platform, RemoteHostPlatform::Macos);
            assert_eq!(current_display_session(), RemoteDisplaySession::Native);
        } else if cfg!(windows) {
            assert_eq!(platform, RemoteHostPlatform::Windows);
            assert_eq!(current_display_session(), RemoteDisplaySession::Native);
        } else {
            assert_eq!(platform, RemoteHostPlatform::Linux);
        }
    }

    #[test]
    fn startup_toggle_persists_reports_and_declines_on_os_or_disk_failure() {
        let dir = tempfile::tempdir().unwrap();
        let backend = MockBackend::default();
        let (adapter, prefs_arc, _) = make_adapter(dir.path(), DesktopPrefs::default(), backend.clone());

        assert_eq!(adapter.settings().startup_enabled, Some(false));
        adapter.apply(RemoteHostChange::Startup(true)).unwrap();
        assert_eq!(adapter.settings().startup_enabled, Some(true));
        assert!(read_persisted_prefs(dir.path()).autostart);
        assert_eq!(lock_unpoisoned(&backend.state).autostart_calls, vec![true]);
        assert_eq!(
            lock_unpoisoned(&backend.state).emitted_events,
            vec!["startup"]
        );

        // Simulated OS failure must NOT mutate prefs or emit an event.
        lock_unpoisoned(&backend.state).fail_autostart = true;
        assert!(matches!(
            adapter.apply(RemoteHostChange::Startup(false)),
            Err(RemoteHostError::Declined)
        ));
        assert!(read_unpoisoned(&prefs_arc).autostart);
        assert!(read_persisted_prefs(dir.path()).autostart);
        assert_eq!(lock_unpoisoned(&backend.state).emitted_events.len(), 1);

        // Persistence failure rolls back OS autostart and preserves in-memory prefs.
        let bad_dir = dir.path().join("missing-subdir");
        let backend2 = MockBackend::default();
        let initial = DesktopPrefs {
            autostart: false,
            ..DesktopPrefs::default()
        };
        let (failing_adapter, prefs2, _) = make_adapter(&bad_dir, initial, backend2.clone());
        assert!(matches!(
            failing_adapter.apply(RemoteHostChange::Startup(true)),
            Err(RemoteHostError::Declined)
        ));
        assert!(!read_unpoisoned(&prefs2).autostart);
        assert_eq!(
            lock_unpoisoned(&backend2.state).autostart_calls,
            vec![true, false]
        );
        assert!(lock_unpoisoned(&backend2.state).emitted_events.is_empty());
    }

    #[test]
    fn hotkey_preset_switches_preserves_options_rolls_back_on_failure_and_rejects_invalid() {
        let dir = tempfile::tempdir().unwrap();
        let backend = MockBackend::default();
        let mut initial_hotkeys = HotkeyPrefs::for_preset(HotkeyPresetId::Standard, TargetPlatform::Windows);
        initial_hotkeys.main_window = Some("Ctrl+Alt+Shift+U".into());
        initial_hotkeys.bare_digits_fast_paste = true;
        initial_hotkeys.experimental_auto_pop = true;
        let initial_prefs = DesktopPrefs {
            hotkey: initial_hotkeys.legacy_hotkey(),
            hotkeys: Some(initial_hotkeys),
            ..DesktopPrefs::default()
        };
        let (adapter, prefs_arc, hotkey_registered) =
            make_adapter(dir.path(), initial_prefs, backend.clone());

        assert_eq!(adapter.settings().hotkey_preset.as_deref(), Some("standard"));
        assert_eq!(
            adapter.settings().available_hotkey_presets,
            vec!["standard", "plain_text_purist", "stack_only"]
        );

        // Switch standard -> plain_text_purist
        adapter
            .apply(RemoteHostChange::HotkeyPreset("plain_text_purist".into()))
            .unwrap();
        assert_eq!(
            adapter.settings().hotkey_preset.as_deref(),
            Some("plain_text_purist")
        );
        let persisted = read_persisted_prefs(dir.path());
        let persisted_hk = persisted.effective_hotkeys();
        assert_eq!(persisted_hk.preset, HotkeyPresetId::PlainTextPurist);
        assert_eq!(persisted_hk.quick_shelf, "Alt+Shift+S");
        assert_eq!(
            persisted_hk.main_window.as_deref(),
            Some("Ctrl+Alt+Shift+U")
        );
        assert!(persisted_hk.bare_digits_fast_paste);
        assert!(persisted_hk.experimental_auto_pop);
        assert!(hotkey_registered.load(Ordering::Relaxed));

        // Switch plain_text_purist -> stack_only
        adapter
            .apply(RemoteHostChange::HotkeyPreset("stack_only".into()))
            .unwrap();
        assert_eq!(
            adapter.settings().hotkey_preset.as_deref(),
            Some("stack_only")
        );
        let persisted_stack = read_persisted_prefs(dir.path()).effective_hotkeys();
        assert_eq!(persisted_stack.preset, HotkeyPresetId::StackOnly);
        assert_eq!(persisted_stack.quick_shelf, "");
        assert_eq!(
            persisted_stack.main_window.as_deref(),
            Some("Ctrl+Alt+Shift+U")
        );
        assert_eq!(
            lock_unpoisoned(&backend.state).emitted_events,
            vec!["hotkey_preset", "hotkey_preset"]
        );

        // Invalid / unknown / control-char presets are rejected without touching registration.
        let reg_count_before = lock_unpoisoned(&backend.state).registered_hotkeys.len();
        for bad in ["", " ", "unknown", "Standard", "standard\n", "stack_only\0"] {
            assert!(matches!(
                adapter.apply(RemoteHostChange::HotkeyPreset(bad.into())),
                Err(RemoteHostError::Declined)
            ));
        }
        assert_eq!(
            lock_unpoisoned(&backend.state).registered_hotkeys.len(),
            reg_count_before
        );

        // Partial OS registration failure rolls back previous shortcuts and preserves state.
        {
            let mut st = lock_unpoisoned(&backend.state);
            st.fail_hotkey_preset = Some(HotkeyPresetId::Standard);
            st.fail_hotkey_partial = true;
        }
        assert!(matches!(
            adapter.apply(RemoteHostChange::HotkeyPreset("standard".into())),
            Err(RemoteHostError::Declined)
        ));
        assert_eq!(
            adapter.settings().hotkey_preset.as_deref(),
            Some("stack_only")
        );
        assert_eq!(
            read_unpoisoned(&prefs_arc).effective_hotkeys().preset,
            HotkeyPresetId::StackOnly
        );
        let reg_history = lock_unpoisoned(&backend.state).registered_hotkeys.clone();
        assert_eq!(
            reg_history.last().map(|hk| hk.preset),
            Some(HotkeyPresetId::StackOnly),
            "failed registration must roll back to previous hotkey preset"
        );
        assert_eq!(lock_unpoisoned(&backend.state).emitted_events.len(), 2);
    }

    #[test]
    fn auto_sync_toggle_persists_invokes_hook_and_confirms_via_settings() {
        let dir = tempfile::tempdir().unwrap();
        let backend = MockBackend::default();
        let (adapter, _, _) = make_adapter(dir.path(), DesktopPrefs::default(), backend.clone());

        assert_eq!(adapter.settings().auto_sync, Some(true));
        adapter.apply(RemoteHostChange::AutoSync(false)).unwrap();
        assert_eq!(adapter.settings().auto_sync, Some(false));
        assert!(!read_persisted_prefs(dir.path()).automatic_clipboard_sync);
        assert_eq!(lock_unpoisoned(&backend.state).auto_sync_calls, vec![false]);
        assert_eq!(
            lock_unpoisoned(&backend.state).emitted_events,
            vec!["auto_sync"]
        );

        adapter.apply(RemoteHostChange::AutoSync(true)).unwrap();
        assert_eq!(adapter.settings().auto_sync, Some(true));
        assert!(read_persisted_prefs(dir.path()).automatic_clipboard_sync);
        assert_eq!(
            lock_unpoisoned(&backend.state).auto_sync_calls,
            vec![false, true]
        );
        assert_eq!(
            lock_unpoisoned(&backend.state).emitted_events,
            vec!["auto_sync", "auto_sync"]
        );

        // Disk persistence failure prevents mutation and avoids invoking auto-sync hook.
        let bad_dir = dir.path().join("nonexistent-dir");
        let backend2 = MockBackend::default();
        let (failing_adapter, _, _) =
            make_adapter(&bad_dir, DesktopPrefs::default(), backend2.clone());
        assert!(matches!(
            failing_adapter.apply(RemoteHostChange::AutoSync(false)),
            Err(RemoteHostError::Declined)
        ));
        assert_eq!(failing_adapter.settings().auto_sync, Some(true));
        assert!(lock_unpoisoned(&backend2.state).auto_sync_calls.is_empty());
        assert!(lock_unpoisoned(&backend2.state).emitted_events.is_empty());
    }

    #[test]
    fn local_only_statuses_have_all_six_unique_capabilities_and_zero_secret_or_path_leakage() {
        let dir = tempfile::tempdir().unwrap();
        let approvals_path = dir.path().join("plugin_approvals.json");
        assert_eq!(read_plugin_approval_indicator(&approvals_path), Some(false));

        std::fs::write(
            &approvals_path,
            r#"{"approved_versions":{"secret-plugin":"/very/secret/path"},"approved_digests":{"secret-plugin":"deadbeef"}}"#,
        )
        .unwrap();
        assert_eq!(read_plugin_approval_indicator(&approvals_path), Some(true));

        let corrupt_path = dir.path().join("corrupt_approvals.json");
        std::fs::write(&corrupt_path, "{broken json").unwrap();
        assert_eq!(read_plugin_approval_indicator(&corrupt_path), None);

        let oversized_path = dir.path().join("oversized_approvals.json");
        std::fs::write(&oversized_path, vec![b' '; (MAX_PLUGIN_APPROVALS_BYTES + 1) as usize])
            .unwrap();
        assert_eq!(read_plugin_approval_indicator(&oversized_path), None);

        let backend = MockBackend::default();
        {
            let mut st = lock_unpoisoned(&backend.state);
            st.display_session = RemoteDisplaySession::Wayland;
            st.os_accessibility = Some(true);
            st.os_permissions = Some(true);
            st.mcp_running = true;
            st.script_plugin_approved = read_plugin_approval_indicator(&approvals_path);
        }

        let prefs = DesktopPrefs {
            relay_token: Some("super-secret-relay-token-999".into()),
            download_dir: Some("/Users/alice/PrivateQuickSaveFolder".into()),
            mcp_enabled: true,
            ..DesktopPrefs::default()
        };
        let (adapter, _, _) = make_adapter(dir.path(), prefs, backend);
        let settings = adapter.settings();

        assert_eq!(settings.local_only_statuses.len(), 6);
        let unique_caps: HashSet<_> = settings
            .local_only_statuses
            .iter()
            .map(|s| serde_json::to_string(&s.capability).unwrap())
            .collect();
        assert_eq!(unique_caps.len(), 6);

        let by_cap: HashMap<_, _> = settings
            .local_only_statuses
            .iter()
            .map(|s| (serde_json::to_string(&s.capability).unwrap(), s.enabled))
            .collect();
        assert_eq!(by_cap["\"os_accessibility\""], Some(true));
        assert_eq!(by_cap["\"mcp_server_auth\""], Some(true));
        assert_eq!(by_cap["\"script_plugin_approval\""], Some(true));
        assert_eq!(by_cap["\"quick_save_folder\""], Some(true));
        assert_eq!(by_cap["\"backup_passphrase\""], Some(false));
        assert_eq!(by_cap["\"os_permissions\""], Some(true));

        // Build full RemoteHostSnapshot and verify valid_settings() and zero secret/path leakage.
        let snapshot = RemoteHostSnapshot {
            host_device_id: unisync_protocol::DeviceId([7; 16]),
            host_name: "Workstation".into(),
            platform: RemoteHostPlatform::Linux,
            display_session: settings.display_session,
            online: true,
            last_seen_ms: 1_700_000_000_000,
            authorized: true,
            granted_scopes: vec![
                RemoteControlScope::Startup,
                RemoteControlScope::Hotkeys,
                RemoteControlScope::WorkSafe,
                RemoteControlScope::SyncPolicy,
                RemoteControlScope::DiagnosticsRead,
            ],
            startup_enabled: settings.startup_enabled,
            hotkey_preset: settings.hotkey_preset,
            available_hotkey_presets: settings.available_hotkey_presets,
            work_safe: Some(false),
            auto_sync: settings.auto_sync,
            incoming_mode: Some(unisync_protocol::ClipboardDownloadMode::SizeLimit),
            limit_bytes: Some(1024),
            local_only_statuses: settings.local_only_statuses,
        };
        assert!(snapshot.valid_settings());

        let wire = serde_json::to_string(&snapshot).unwrap();
        assert!(!wire.contains("super-secret-relay-token-999"));
        assert!(!wire.contains("PrivateQuickSaveFolder"));
        assert!(!wire.contains("secret-plugin"));
        assert!(!wire.contains("deadbeef"));
        assert!(!wire.contains("14130"));
    }

    async fn start_test_engine(
        dir: &Path,
        name: &str,
        platform: PlatformKind,
    ) -> Arc<UniSyncEngine> {
        let mut cfg = EngineConfig::default_for(dir.to_path_buf(), name.to_string(), platform);
        cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        cfg.url_previews_enabled = false;
        UniSyncEngine::start(cfg).await.expect("start engine")
    }

    async fn pair_engines(host: &Arc<UniSyncEngine>, peer: &Arc<UniSyncEngine>) {
        let offer = host
            .start_pairing_acceptor(PairingMode::Pin6, 60)
            .expect("start pairing");
        let pin = offer.pin6.expect("pin6");
        peer.pair_with_pin(host.local_quic_addr(), &pin)
            .await
            .expect("pair with pin");
        let host_id = host.device_id();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !peer
                .connected_peers()
                .await
                .iter()
                .any(|(id, _)| *id == host_id)
            {
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("paired peer connected to host");
    }

    #[tokio::test]
    async fn live_engine_integration_with_desktop_remote_host_adapter_and_grant_isolation() {
        let dir = tempfile::tempdir().unwrap();
        let host_dir = dir.path().join("host");
        std::fs::create_dir_all(&host_dir).unwrap();

        let host = start_test_engine(&host_dir, "Desktop Host", PlatformKind::Windows).await;
        let phone =
            start_test_engine(&dir.path().join("phone"), "Personal iPhone", PlatformKind::Ios)
                .await;
        let desktop_peer = start_test_engine(
            &dir.path().join("laptop"),
            "Second Laptop",
            PlatformKind::MacOs,
        )
        .await;
        let team_phone = start_test_engine(
            &dir.path().join("team-phone"),
            "Teammate Android",
            PlatformKind::Android,
        )
        .await;

        pair_engines(&host, &phone).await;
        pair_engines(&host, &desktop_peer).await;

        let team = host
            .create_team_circle(CreateTeamCircleParams::default())
            .expect("create team circle");
        team_phone
            .join_team_circle_room_code(
                team.team_circle_id,
                host.local_quic_addr(),
                &team.room_code.expect("room code"),
            )
            .await
            .expect("join team");

        let backend = MockBackend::default();
        let (adapter, _, _) = make_adapter(&host_dir, DesktopPrefs::default(), backend.clone());
        host.set_remote_host_delegate(Some(Arc::new(adapter)));

        // Eligible controllers must strictly include ONLY Personal Circle mobile devices.
        let initial_state =
            crate::v5_commands::remote_control::load_remote_control_grants_state(&host)
                .await
                .expect("load grants state");
        assert!(initial_state.grants.is_empty());
        assert_eq!(initial_state.eligible_peers.len(), 1);
        assert_eq!(
            initial_state.eligible_peers[0].device_id,
            phone.device_id().to_hex()
        );
        assert_eq!(initial_state.eligible_peers[0].platform, "Ios");
        assert!(initial_state.eligible_peers[0].grant.is_none());

        // Grant all 5 scopes to the personal phone.
        let all_scopes = vec![
            RemoteControlScope::Startup,
            RemoteControlScope::Hotkeys,
            RemoteControlScope::WorkSafe,
            RemoteControlScope::SyncPolicy,
            RemoteControlScope::DiagnosticsRead,
        ];
        let grant = host
            .set_remote_grant(phone.device_id(), all_scopes.clone(), "Personal iPhone".into())
            .expect("set remote grant");
        assert_eq!(grant.granted_scopes, all_scopes);
        assert_eq!(host.list_remote_grants().unwrap().len(), 1);

        // Team-only phone is forbidden even though it is on Android and in a Team Circle.
        assert_eq!(
            team_phone
                .request_remote_control(host.device_id(), RemoteControlAction::FetchSnapshot)
                .await
                .status,
            RemoteControlResultStatus::TeamPeerForbidden
        );

        // Live RPC: Startup, HotkeyPreset, AutoSync, and LocalOnly rejection.
        let snap_reply = phone
            .request_remote_control(host.device_id(), RemoteControlAction::FetchSnapshot)
            .await;
        assert_eq!(snap_reply.status, RemoteControlResultStatus::Confirmed);
        let snap = snap_reply.snapshot.expect("snapshot");
        assert!(snap.valid_settings());
        assert_eq!(snap.local_only_statuses.len(), 6);
        assert_eq!(snap.startup_enabled, Some(false));
        assert_eq!(snap.hotkey_preset.as_deref(), Some("standard"));
        assert_eq!(snap.auto_sync, Some(true));

        let startup_reply = phone
            .request_remote_control(host.device_id(), RemoteControlAction::SetStartup(true))
            .await;
        assert_eq!(startup_reply.status, RemoteControlResultStatus::Confirmed);
        assert_eq!(startup_reply.snapshot.unwrap().startup_enabled, Some(true));
        assert!(read_persisted_prefs(&host_dir).autostart);

        let hk_reply = phone
            .request_remote_control(
                host.device_id(),
                RemoteControlAction::SetHotkeyPreset("plain_text_purist".into()),
            )
            .await;
        assert_eq!(hk_reply.status, RemoteControlResultStatus::Confirmed);
        assert_eq!(
            hk_reply.snapshot.unwrap().hotkey_preset.as_deref(),
            Some("plain_text_purist")
        );
        assert_eq!(
            read_persisted_prefs(&host_dir).effective_hotkeys().preset,
            HotkeyPresetId::PlainTextPurist
        );

        let auto_sync_reply = phone
            .request_remote_control(host.device_id(), RemoteControlAction::SetAutoSync(false))
            .await;
        assert_eq!(auto_sync_reply.status, RemoteControlResultStatus::Confirmed);
        assert_eq!(auto_sync_reply.snapshot.unwrap().auto_sync, Some(false));
        assert!(!read_persisted_prefs(&host_dir).automatic_clipboard_sync);

        let local_only_reply = phone
            .request_remote_control(
                host.device_id(),
                RemoteControlAction::SetLocalOnly(LocalOnlyCapability::McpServerAuth),
            )
            .await;
        assert_eq!(
            local_only_reply.status,
            RemoteControlResultStatus::LocalApprovalRequired
        );

        assert_eq!(
            lock_unpoisoned(&backend.state).emitted_events,
            vec!["startup", "hotkey_preset", "auto_sync"]
        );

        // Revoke grant -> immediately unauthorized.
        assert!(host.revoke_remote_grant(phone.device_id()).unwrap());
        assert!(host.list_remote_grants().unwrap().is_empty());
        assert_eq!(
            phone
                .request_remote_control(host.device_id(), RemoteControlAction::FetchSnapshot)
                .await
                .status,
            RemoteControlResultStatus::Unauthorized
        );

        // Clearing delegate disables host controls cleanly on shutdown.
        host.set_remote_host_delegate(None);
        host.shutdown();
        phone.shutdown();
        desktop_peer.shutdown();
        team_phone.shutdown();
    }
}
