//! Tauri Overlay Window Orchestration (`CD-12`), DPI-Aware Caret/Cursor Placement,
//! Ephemeral Auto-GC (`60s` Ambient HUD / `15s` Shelf Popover), `15m` Drag Staging (`CD-15`),
//! Wayland/CLI `owner_ipc` Overlay Triggers, and Paste Stack DTO Integration.
//!
//! ## Window Topology (`CD-12`)
//! 1. `main` — Main Split Studio (declared in `tauri.conf.json`)
//! 2. `quick-overlay` — pre-warmed transparent window shared by Copied Stack and Quick Shelf.
//!    `quick-overlay-work` hosts both modes on a separate, permanently Work-only surface.
//! 3. `ambient-hud` — LAZY non-activating right-edge HUD stack (`index.html?window=ambient-hud`)
//!    with a `60s` auto-GC task destroying the WebView after 60s hidden/idle (`0 MB idle`)
//! 4. `shelf-popover` — EPHEMERAL popover (`index.html?window=shelf-popover`) for `+N` device
//!    overflow and `<= 420×340px` Quick Look, with a `15s` auto-GC task after hide (`0 MB idle`)

#[cfg(test)]
use crate::paste_stack::PasteStackPopResultDto;
use crate::paste_stack::{
    now_unix_ms, paste_entry_from_record, PasteStackEntry, PasteStackItemMeta, PasteStackMode,
    PasteStackState, PasteStackStateDto,
};
use crate::v5_commands::dtos::{SpacesStateDto, EVENT_SPACES_CHANGED};
use crate::v5_commands::spaces::spaces_state_to_dto;
use crate::positioning::{
    compute_ambient_hud_placement, compute_peek_placement, compute_shelf_placement,
    compute_shelf_popover_placement, preserve_vertical_edge, resolve_monitor_and_place_stack,
    AnchorRect, AnchorSource, CoordSpace, OverlayWindowRect, PeekSide, StackPlacement,
    WorkAreaRect, AMBIENT_HUD_MAX_HEIGHT_LOGICAL, AMBIENT_HUD_MIN_HEIGHT_LOGICAL,
    PEEK_DEFAULT_WIDTH_LOGICAL, SHELF_POPOVER_DEVICES_HEIGHT_LOGICAL,
    SHELF_POPOVER_DEVICES_WIDTH_LOGICAL, SHELF_POPOVER_QUICK_LOOK_HEIGHT_LOGICAL,
    SHELF_POPOVER_QUICK_LOOK_WIDTH_LOGICAL, STACK_DEFAULT_WIDTH_LOGICAL,
    STACK_MAX_IDLE_HEIGHT_LOGICAL,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, PhysicalPosition, PhysicalSize,
    Theme as WindowTheme, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};
use tracing::{debug, info};
use unisync_protocol::PasteRecord;
use uuid::Uuid;

// -----------------------------------------------------------------------------
// Lean 4-Label Window Topology Constants (CD-12) & Event Names
// -----------------------------------------------------------------------------

pub const MAIN_WINDOW_LABEL: &str = "main";
pub const QUICK_OVERLAY_LABEL: &str = "quick-overlay";
// This surface only draws Work clips, including frames cached by the native compositor.
pub const WORK_OVERLAY_LABEL: &str = "quick-overlay-work";
pub const QUICK_OVERLAY_LABELS: [&str; 2] = [QUICK_OVERLAY_LABEL, WORK_OVERLAY_LABEL];
pub const AMBIENT_HUD_LABEL: &str = "ambient-hud";
pub const SHELF_POPOVER_LABEL: &str = "shelf-popover";

pub const ALL_WINDOW_LABELS: [&str; 5] = [
    MAIN_WINDOW_LABEL,
    QUICK_OVERLAY_LABEL,
    WORK_OVERLAY_LABEL,
    AMBIENT_HUD_LABEL,
    SHELF_POPOVER_LABEL,
];

/// Transparent overlay routes that must mark `<html>` transparent before render-blocking CSS paints.
#[allow(dead_code)]
pub const TRANSPARENT_OVERLAY_WINDOW_ROUTES: [&str; 5] = [
    QUICK_OVERLAY_LABEL,
    WORK_OVERLAY_LABEL,
    AMBIENT_HUD_LABEL,
    SHELF_POPOVER_LABEL,
    "otp-pill",
];

/// Builds a document-start initialization script attached via
/// `WebviewWindowBuilder::initialization_script` for all transparent overlay windows.
///
/// Sets `document.documentElement.dataset.window` and
/// `document.documentElement.dataset.surface = "transparent"` before render-blocking production
/// stylesheets (`body { background: var(--void); }`) can paint an opaque rectangle on WKWebView /
/// WebView2 while deferred ES modules are still loading.
pub fn transparent_window_init_script(window_route: &str) -> String {
    let route_json =
        serde_json::to_string(window_route).expect("window route serializes to JSON string");
    format!(
        "(function(){{var route={route_json};var apply=function(){{var root=document.documentElement;if(!root)return false;root.dataset.window=route;root.dataset.surface=\"transparent\";return true;}};if(!apply()){{var mo=typeof MutationObserver===\"function\"?new MutationObserver(function(){{if(apply())mo.disconnect();}}):null;if(mo)mo.observe(document,{{childList:true}});document.addEventListener(\"DOMContentLoaded\",function(){{apply();if(mo)mo.disconnect();}},{{once:true}});}}}})();"
    )
}

pub const EVENT_OVERLAY_OPEN: &str = "unisync://overlay-open";
const EVENT_WORK_OVERLAY_OPEN: &str = "unisync://work-overlay-open";
const EVENT_OVERLAY_REPLACED: &str = "unisync://overlay-replaced";
// The first open also loads the page, which takes seconds on a busy computer.
const WORK_OVERLAY_OPEN_TIMEOUT: Duration = Duration::from_secs(8);
pub const EVENT_AMBIENT_HUD: &str = "unisync://ambient-hud";
pub const EVENT_SHELF_POPOVER: &str = "unisync://shelf-popover";
pub const EVENT_FOCUS_MAIN_ITEM: &str = "unisync://focus-main-item";
pub const EVENT_PASTE_STACK_CHANGED: &str = "unisync://paste-stack-changed";
pub const EVENT_APPEARANCE_CHANGED: &str = "unisync://appearance-changed";

/// Idle hidden time after which the lazy `ambient-hud` WebView is destroyed to reclaim RAM.
pub const AMBIENT_HUD_AUTO_GC_TTL: Duration = Duration::from_secs(60);
/// Idle hidden time after which the ephemeral `shelf-popover` WebView is destroyed.
pub const SHELF_POPOVER_AUTO_GC_TTL: Duration = Duration::from_secs(15);
/// Time-to-live for temporary drag-out staged files under `<data_dir>/staging/drag-*/` (`CD-15`).
pub const DRAG_STAGING_TTL: Duration = Duration::from_secs(15 * 60);
/// Sweep interval for the background drag-staging GC task.
pub const DRAG_STAGING_GC_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// Directory prefix inside `<data_dir>/staging/` isolating `15m` drag-out batches from 24h file bundles.
pub const DRAG_STAGING_BATCH_PREFIX: &str = "drag-";

fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// -----------------------------------------------------------------------------
// Overlay, Ambient HUD, Shelf Popover & Drag-Staging DTOs (matching types.ts)
// -----------------------------------------------------------------------------

/// Active visual surface rendered inside the single pre-warmed `quick-overlay` WebView.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayMode {
    #[default]
    Stack,
    Shelf,
}

/// Payload emitted on `"unisync://overlay-open"` matching `OverlayOpenPayload` in `types.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlayOpenPayload {
    pub mode: OverlayMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_app_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_app_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_is_elevated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_auto_paste: Option<bool>,
    /// macOS only: pasting is blocked by the missing permission, not by a missing target app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_paste_permission: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_space: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peek_side: Option<PeekSide>,
    /// Always the engine's own state, so an overlay kept warm never opens on what it last knew.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spaces: Option<SpacesStateDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy_veil: Option<bool>,
}

impl OverlayOpenPayload {
    /// Constructs a minimal payload for opening `quick-overlay` in `mode`.
    pub fn for_mode(mode: OverlayMode) -> Self {
        Self {
            mode,
            target_app_name: None,
            target_app_id: None,
            target_is_elevated: None,
            can_auto_paste: None,
            needs_paste_permission: None,
            initial_query: None,
            initial_device_id: None,
            initial_space: None,
            peek_side: None,
            spaces: None,
            privacy_veil: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkOverlayOpen {
    id: u64,
    payload: OverlayOpenPayload,
}

#[derive(Debug)]
struct PendingWorkOverlay {
    request: WorkOverlayOpen,
    deadline: Instant,
    #[cfg(target_os = "linux")]
    linux_x11_window_id: Option<u32>,
}

#[derive(Debug, Default)]
struct WorkOverlayPresentation {
    next_id: u64,
    pending: Option<PendingWorkOverlay>,
}

impl WorkOverlayPresentation {
    fn begin(&mut self) -> u64 {
        self.pending = None;
        self.next_id += 1;
        self.next_id
    }

    fn prepare(
        &mut self,
        id: u64,
        payload: OverlayOpenPayload,
        target: &TargetAppContext,
        now: Instant,
    ) -> Option<WorkOverlayOpen> {
        #[cfg(not(target_os = "linux"))]
        let _ = target;
        if id != self.next_id {
            return None;
        }
        let request = WorkOverlayOpen { id, payload };
        self.pending = Some(PendingWorkOverlay {
            request: request.clone(),
            deadline: now + WORK_OVERLAY_OPEN_TIMEOUT,
            #[cfg(target_os = "linux")]
            linux_x11_window_id: target.linux_x11_window_id,
        });
        Some(request)
    }

    fn pending(&self, now: Instant) -> Option<&PendingWorkOverlay> {
        self.pending.as_ref().filter(|open| now < open.deadline)
    }

    fn acknowledge(&mut self, id: u64, now: Instant) -> Option<PendingWorkOverlay> {
        if self.pending(now)?.request.id != id {
            return None;
        }
        self.pending.take()
    }
}

/// Optional partial overlay fields passed to `switch_quick_overlay_mode(mode, payload?)`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlayOpenPartialPayload {
    pub target_app_name: Option<String>,
    pub target_app_id: Option<String>,
    pub target_is_elevated: Option<bool>,
    pub can_auto_paste: Option<bool>,
    pub initial_query: Option<String>,
    pub initial_device_id: Option<String>,
    pub initial_space: Option<String>,
    pub peek_side: Option<PeekSide>,
    pub privacy_veil: Option<bool>,
}

/// Payload emitted on `"unisync://ambient-hud"` matching `AmbientHudStateDto` in `types.ts`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AmbientHudStateDto {
    pub active_otps: Vec<serde_json::Value>,
    pub paste_stack: PasteStackStateDto,
    pub pending_team_offers: Vec<serde_json::Value>,
    pub privacy_veil: bool,
    pub work_safe: bool,
    pub mask_otp_by_default: bool,
}

impl AmbientHudStateDto {
    /// Returns `true` when at least one satellite card should be visible inside `ambient-hud`,
    /// respecting `CD-15` Privacy Veil suppression of OTP and Team Arrival Blade previews.
    pub fn has_visible_content(&self) -> bool {
        !self.privacy_veil
            && (!self.active_otps.is_empty()
                || self.paste_stack.armed
                || !self.paste_stack.items.is_empty()
                || !self.pending_team_offers.is_empty())
    }

    /// Estimates the logical height needed by active satellites in the right-edge HUD stack.
    pub fn estimated_logical_height(&self) -> f64 {
        let mut h: f64 = 16.0; // vertical outer padding
        if !self.privacy_veil && !self.active_otps.is_empty() {
            // Reserve room for the three card rows, progress track and shadow bleed.
            h += 160.0;
        }
        if !self.privacy_veil && (self.paste_stack.armed || !self.paste_stack.items.is_empty()) {
            h += 50.0;
            if self.active_otps.is_empty() && self.pending_team_offers.is_empty() {
                // Keep space above the solo queue for its upwards-opening menu.
                h = h.max(180.0);
            }
        }
        if !self.privacy_veil && !self.pending_team_offers.is_empty() {
            let visible_blades = self.pending_team_offers.len().min(2) as f64;
            h += visible_blades * 244.0;
            if self.pending_team_offers.len() > 2 {
                h += 24.0;
            }
        }
        h.clamp(AMBIENT_HUD_MIN_HEIGHT_LOGICAL, AMBIENT_HUD_MAX_HEIGHT_LOGICAL)
    }
}

/// Tagged mode payload emitted on `"unisync://shelf-popover"` matching `ShelfPopoverMode` in `types.ts`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum ShelfPopoverMode {
    #[serde(rename = "devices")]
    Devices {
        #[serde(default)]
        active_device_id: Option<String>,
        #[serde(default)]
        space_scope: Option<String>,
    },
    #[serde(rename = "quick-look")]
    QuickLook {
        item_id: String,
        #[serde(default)]
        item: Option<serde_json::Value>,
    },
}

/// Optional screen anchor rectangle passed from the frontend to `open_shelf_popover`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ShelfPopoverAnchorRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Result returned by [`stage_items_for_drag`] matching `api.stageItemsForDrag` in `api.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedDragResult {
    pub staged_paths: Vec<String>,
    pub expires_at_ms: i64,
}

/// Input descriptor for staging an item into `<data_dir>/staging/drag-<batch>/` (`CD-15`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DragStageItem {
    /// Copy an existing local file into the drag batch.
    ExistingFile {
        source_path: PathBuf,
        display_name: Option<String>,
        received: bool,
    },
    /// Write raw binary bytes (e.g., cached image or hydrated representation) into a temp file.
    Bytes { filename: String, bytes: Vec<u8> },
    /// Write UTF-8 text or URL content into a temp `.txt` / `.url` snippet file.
    Text { filename: String, text: String },
}

// -----------------------------------------------------------------------------
// Captured External Target App Metadata & Runtime State
// -----------------------------------------------------------------------------

/// Captured metadata about the external target application that was active before summoning an overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetAppContext {
    pub app_name: Option<String>,
    pub app_id: Option<String>,
    pub is_elevated: bool,
    pub can_auto_paste: bool,
    /// Native Win32 HWND captured on Windows (`0` on other platforms).
    pub win_hwnd: isize,
    /// Native X11 Window ID captured on Linux X11 (`None` on Wayland / other platforms).
    pub linux_x11_window_id: Option<u32>,
}

impl Default for TargetAppContext {
    fn default() -> Self {
        Self {
            app_name: None,
            app_id: None,
            is_elevated: false,
            can_auto_paste: true,
            win_hwnd: 0,
            linux_x11_window_id: None,
        }
    }
}

/// Thread-safe orchestration state owned by `AppState` for the overlay topology,
/// target focus tracking, auto-GC timers, and the in-memory sequential Paste Stack.
#[derive(Debug)]
pub struct OverlayRuntimeState {
    // Shared by all WebViews and global hotkeys for this app session only.
    content_hidden: Arc<AtomicBool>,
    active_quick_overlay: Mutex<(&'static str, OverlayMode)>,
    work_presentation: Mutex<WorkOverlayPresentation>,
    quick_window_creation: Mutex<()>,
    last_stack_placement: Mutex<Option<StackPlacement>>,
    summon_anchor: Mutex<Option<(AnchorRect, Option<WorkAreaRect>)>>,
    ambient_hud_gc_pending: AtomicBool,
    ambient_hud_page_loaded: AtomicBool,
    /// Height estimated from the queued cards, then the height the page measured.
    ambient_hud_heights: Mutex<(f64, f64)>,
    last_target: Mutex<TargetAppContext>,
    paste_target: Mutex<Option<crate::paste_target::PasteTarget>>,
    current_theme: Mutex<Option<WindowTheme>>,
    ambient_hud_gc_gen: Arc<AtomicU64>,
    shelf_popover_gc_gen: Arc<AtomicU64>,
    paste_stack: Mutex<PasteStackState>,
}

impl Default for OverlayRuntimeState {
    fn default() -> Self {
        Self::new()
    }
}

impl OverlayRuntimeState {
    pub fn new() -> Self {
        Self {
            content_hidden: Arc::new(AtomicBool::new(false)),
            active_quick_overlay: Mutex::new((QUICK_OVERLAY_LABEL, OverlayMode::Stack)),
            work_presentation: Mutex::new(WorkOverlayPresentation::default()),
            quick_window_creation: Mutex::new(()),
            last_stack_placement: Mutex::new(None),
            summon_anchor: Mutex::new(None),
            ambient_hud_gc_pending: AtomicBool::new(false),
            ambient_hud_page_loaded: AtomicBool::new(false),
            ambient_hud_heights: Mutex::new((0.0, 0.0)),
            last_target: Mutex::new(TargetAppContext::default()),
            paste_target: Mutex::new(None),
            current_theme: Mutex::new(None),
            ambient_hud_gc_gen: Arc::new(AtomicU64::new(0)),
            shelf_popover_gc_gen: Arc::new(AtomicU64::new(0)),
            paste_stack: Mutex::new(PasteStackState::new()),
        }
    }

    pub fn content_hidden(&self) -> bool {
        self.content_hidden.load(Ordering::Acquire)
    }

    pub fn set_content_hidden(&self, hidden: bool) {
        self.content_hidden.store(hidden, Ordering::Release);
    }

    pub fn require_visible_content(&self) -> Result<(), String> {
        if self.content_hidden() {
            return Err("Show content in UniSync first".into());
        }
        Ok(())
    }

    pub fn active_mode(&self) -> OverlayMode {
        lock_unpoisoned(&self.active_quick_overlay).1
    }

    pub(crate) fn paste_target(&self) -> Option<crate::paste_target::PasteTarget> {
        *lock_unpoisoned(&self.paste_target)
    }

    pub fn last_target(&self) -> TargetAppContext {
        lock_unpoisoned(&self.last_target).clone()
    }

    pub fn set_last_target(&self, target: TargetAppContext) {
        *lock_unpoisoned(&self.last_target) = target;
    }

    pub fn set_theme(&self, theme: Option<WindowTheme>) {
        *lock_unpoisoned(&self.current_theme) = theme;
    }

    pub fn current_theme(&self) -> Option<WindowTheme> {
        *lock_unpoisoned(&self.current_theme)
    }

    /// Provides synchronized mutable access to the in-memory [`PasteStackState`].
    pub fn with_paste_stack<R>(&self, f: impl FnOnce(&mut PasteStackState) -> R) -> R {
        let mut guard = lock_unpoisoned(&self.paste_stack);
        f(&mut guard)
    }

    /// Returns a frontend-exact [`PasteStackStateDto`] at the current wall-clock timestamp.
    pub fn paste_stack_state_dto(&self) -> PasteStackStateDto {
        let now = now_unix_ms();
        lock_unpoisoned(&self.paste_stack).to_state_dto(now)
    }
}

// -----------------------------------------------------------------------------
// Platform Bridges (Windows, Linux, macOS Phase 4 FFI)
// -----------------------------------------------------------------------------

struct CapturedPlatformSummon {
    anchor: AnchorRect,
    target: Option<TargetAppContext>,
    override_work_area: Option<WorkAreaRect>,
}

#[cfg(target_os = "windows")]
mod windows_bridge {
    use super::*;
    use unisync_platform_windows::{
        configure_instant_overlay_window, disable_dwm_transitions_and_round,
        get_caret_or_cursor_rect, get_foreground_app_info, make_hwnd_non_activating,
        CaretAnchorSource,
    };

    pub fn configure_quick_overlay(win: &WebviewWindow) {
        if let Ok(hwnd) = win.hwnd() {
            let _ = configure_instant_overlay_window(hwnd.0 as isize);
        }
    }

    pub fn configure_passive_hud(win: &WebviewWindow) {
        if let Ok(hwnd) = win.hwnd() {
            let raw = hwnd.0 as isize;
            let _ = make_hwnd_non_activating(raw);
            let _ = disable_dwm_transitions_and_round(raw);
        }
    }

    pub fn capture_summon_context(app: &AppHandle) -> CapturedPlatformSummon {
        let target = get_foreground_app_info().and_then(|info| {
            if info.hwnd == 0 || is_own_window_hwnd(app, info.hwnd) {
                return None;
            }
            let app_name = (!info.process_name.trim().is_empty()).then_some(info.process_name);
            let app_id = (!info.executable_name.trim().is_empty()).then_some(info.executable_name);
            Some(TargetAppContext {
                app_name,
                app_id,
                is_elevated: info.is_elevated,
                can_auto_paste: !info.is_elevated,
                win_hwnd: info.hwnd,
                linux_x11_window_id: None,
            })
        });

        let anchor = match get_caret_or_cursor_rect() {
            Ok(rect) => AnchorRect {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
                source: match rect.source {
                    CaretAnchorSource::UiAutomation | CaretAnchorSource::Win32Caret => {
                        AnchorSource::TextCaret
                    }
                    CaretAnchorSource::Cursor => AnchorSource::MousePointer,
                },
                space: CoordSpace::PhysicalPx,
            },
            Err(_) => AnchorRect {
                x: 0,
                y: 0,
                width: 0,
                height: 0,
                source: AnchorSource::MonitorCenter,
                space: CoordSpace::PhysicalPx,
            },
        };

        CapturedPlatformSummon {
            anchor,
            target,
            override_work_area: None,
        }
    }
}

#[cfg(target_os = "linux")]
mod linux_bridge {
    use super::*;
    use unisync_platform_linux::{
        configure_x11_overlay_window, detect_overlay_capabilities, get_linux_cursor_anchor,
        get_x11_active_window, DisplayBackend, LinuxOverlayAnchorStrategy,
    };

    #[allow(dead_code)]
    pub fn apply_x11_overlay_hints(window_id: u32) -> Result<(), String> {
        configure_x11_overlay_window(window_id).map_err(|e| e.to_string())
    }

    /// Applies EWMH overlay hints to our newly focused X11 overlay window when running on X11.
    pub fn configure_active_x11_overlay(prev_external_xid: Option<u32>) {
        let caps = detect_overlay_capabilities();
        if caps.display_backend != DisplayBackend::X11 {
            return;
        }
        if let Ok(Some(active_xid)) = get_x11_active_window() {
            if Some(active_xid) != prev_external_xid {
                let _ = configure_x11_overlay_window(active_xid);
            }
        }
    }

    pub fn capture_summon_context() -> CapturedPlatformSummon {
        let cursor = get_linux_cursor_anchor();
        let can_auto_paste = match cursor.capabilities.display_backend {
            DisplayBackend::X11 => {
                cursor.active_window.is_some() && crate::paste_target::x11_paste_available()
            }
            DisplayBackend::Wayland => cursor.capabilities.auto_paste.can_auto_paste,
        };
        let target = cursor.active_window.as_ref().map(|win| TargetAppContext {
            app_name: Some(win.app_name.clone()),
            app_id: win.wm_class.clone().or_else(|| win.wm_instance.clone()),
            is_elevated: false,
            can_auto_paste,
            win_hwnd: 0,
            linux_x11_window_id: Some(win.window_id),
        });

        let anchor = match (cursor.strategy, cursor.x, cursor.y) {
            (LinuxOverlayAnchorStrategy::CursorPoint, Some(x), Some(y)) => AnchorRect {
                x,
                y,
                width: 1,
                height: 16,
                source: AnchorSource::MousePointer,
                space: CoordSpace::PhysicalPx,
            },
            _ => AnchorRect {
                x: 0,
                y: 0,
                width: 0,
                height: 0,
                source: AnchorSource::MonitorCenter,
                space: CoordSpace::PhysicalPx,
            },
        };

        CapturedPlatformSummon {
            anchor,
            target: target.or_else(|| {
                Some(TargetAppContext {
                    can_auto_paste,
                    ..TargetAppContext::default()
                })
            }),
            override_work_area: None,
        }
    }
}

#[cfg(target_os = "macos")]
mod macos_bridge {
    use super::*;
    use unisync_platform_macos::{
        configure_key_only_panel, configure_passive_hud_panel, dismiss_panel,
        get_caret_or_cursor_rect, get_frontmost_app_info, is_accessibility_trusted,
        remember_frontmost_app, summon_key_only_panel, summon_passive_hud_panel,
        visible_frame_for_logical_point, CaretRectSource,
    };

    pub fn configure_key_panel(win: &WebviewWindow) {
        if let Ok(ns_win) = win.ns_window() {
            let _ = unsafe { configure_key_only_panel(ns_win) };
        }
    }

    pub fn configure_hud_panel(win: &WebviewWindow) {
        if let Ok(ns_win) = win.ns_window() {
            let _ = unsafe { configure_passive_hud_panel(ns_win) };
        }
    }

    pub fn summon_key_panel(win: &WebviewWindow) {
        if let Ok(ns_win) = win.ns_window() {
            let _ = unsafe { summon_key_only_panel(ns_win) };
        } else {
            let _ = win.show();
            let _ = win.set_focus();
        }
    }

    pub fn summon_hud_panel(win: &WebviewWindow) {
        if let Ok(ns_win) = win.ns_window() {
            let _ = unsafe { summon_passive_hud_panel(ns_win) };
        } else {
            let _ = win.show();
        }
    }

    pub fn dismiss(win: &WebviewWindow) {
        if let Ok(ns_win) = win.ns_window() {
            let _ = unsafe { dismiss_panel(ns_win) };
        }
        let _ = win.hide();
    }

    pub fn capture_summon_context() -> CapturedPlatformSummon {
        let _ = remember_frontmost_app();
        let frontmost = get_frontmost_app_info().ok();
        let can_auto_paste = frontmost
            .as_ref()
            .map(|info| info.ax_trusted)
            .unwrap_or_else(|| is_accessibility_trusted(false));

        let target = frontmost.map(|info| {
            let app_name = info
                .localized_name
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let app_id = info
                .bundle_id
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            TargetAppContext {
                app_name,
                app_id,
                is_elevated: false,
                can_auto_paste,
                win_hwnd: 0,
                linux_x11_window_id: None,
            }
        });

        let rect = get_caret_or_cursor_rect();
        let source = match rect.source {
            CaretRectSource::TextCaret => AnchorSource::TextCaret,
            CaretRectSource::MousePointer => AnchorSource::MousePointer,
        };
        let (anchor, override_work_area) = if rect.x.is_finite() && rect.y.is_finite() {
            let ax = rect.x.round() as i32;
            let ay = rect.y.round() as i32;
            let work_area =
                visible_frame_for_logical_point(rect.x, rect.y).map(|frame| WorkAreaRect {
                    x: frame.x.round() as i32,
                    y: frame.y.round() as i32,
                    width: frame.width.round() as i32,
                    height: frame.height.round() as i32,
                    scale_factor: 1.0,
                    is_primary: true,
                });
            (
                AnchorRect {
                    x: ax,
                    y: ay,
                    width: if rect.width.is_finite() {
                        rect.width.round().max(0.0) as i32
                    } else {
                        0
                    },
                    height: if rect.height.is_finite() {
                        rect.height.round().max(0.0) as i32
                    } else {
                        0
                    },
                    source,
                    space: CoordSpace::LogicalPt,
                },
                work_area,
            )
        } else {
            (
                AnchorRect {
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                    source: AnchorSource::MonitorCenter,
                    space: CoordSpace::LogicalPt,
                },
                None,
            )
        };

        CapturedPlatformSummon {
            anchor,
            target,
            override_work_area,
        }
    }
}

fn native_coord_space() -> CoordSpace {
    if cfg!(target_os = "macos") {
        CoordSpace::LogicalPt
    } else {
        CoordSpace::PhysicalPx
    }
}

fn collect_monitor_work_areas(win: &WebviewWindow, space: CoordSpace) -> Vec<WorkAreaRect> {
    let primary_name = win
        .primary_monitor()
        .ok()
        .flatten()
        .and_then(|m| m.name().cloned());

    let to_work_area = |monitor: &tauri::Monitor, is_primary: bool| -> WorkAreaRect {
        let scale = monitor.scale_factor().max(0.5);
        let work = monitor.work_area();
        match space {
            CoordSpace::PhysicalPx => WorkAreaRect {
                x: work.position.x,
                y: work.position.y,
                width: work.size.width as i32,
                height: work.size.height as i32,
                scale_factor: scale,
                is_primary,
            },
            CoordSpace::LogicalPt => WorkAreaRect {
                x: (work.position.x as f64 / scale).round() as i32,
                y: (work.position.y as f64 / scale).round() as i32,
                width: (work.size.width as f64 / scale).round() as i32,
                height: (work.size.height as f64 / scale).round() as i32,
                scale_factor: scale,
                is_primary,
            },
        }
    };

    if let Ok(monitors) = win.available_monitors() {
        if !monitors.is_empty() {
            let mut out: Vec<WorkAreaRect> = monitors
                .iter()
                .enumerate()
                .map(|(idx, m)| {
                    let is_primary = match (&primary_name, m.name()) {
                        (Some(p), Some(cur)) => p == cur,
                        _ => idx == 0,
                    };
                    to_work_area(m, is_primary)
                })
                .collect();
            if !out.iter().any(|m| m.is_primary) {
                out[0].is_primary = true;
            }
            return out;
        }
    }

    if let Some(m) = win
        .primary_monitor()
        .ok()
        .flatten()
        .or_else(|| win.current_monitor().ok().flatten())
    {
        return vec![to_work_area(&m, true)];
    }

    Vec::new()
}

fn apply_native_window_bounds(
    win: &WebviewWindow,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    space: CoordSpace,
) {
    let w = width.max(1);
    let h = height.max(1);
    match space {
        CoordSpace::PhysicalPx => {
            let _ = win.set_position(PhysicalPosition::new(x, y));
            let _ = win.set_size(PhysicalSize::new(w as u32, h as u32));
            let _ = win.set_position(PhysicalPosition::new(x, y));
        }
        CoordSpace::LogicalPt => {
            let _ = win.set_size(LogicalSize::new(w as f64, h as f64));
            let _ = win.set_position(LogicalPosition::new(x as f64, y as f64));
        }
    }
}

fn capture_platform_summon(app: &AppHandle) -> CapturedPlatformSummon {
    #[cfg(target_os = "windows")]
    {
        windows_bridge::capture_summon_context(app)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = app;
        linux_bridge::capture_summon_context()
    }
    #[cfg(target_os = "macos")]
    {
        let _ = app;
        macos_bridge::capture_summon_context()
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        let _ = app;
        CapturedPlatformSummon {
            anchor: AnchorRect {
                x: 0,
                y: 0,
                width: 0,
                height: 0,
                source: AnchorSource::MonitorCenter,
                space: CoordSpace::PhysicalPx,
            },
            target: None,
            override_work_area: None,
        }
    }
}

/// Explicitly applies X11 EWMH utility/topmost/skip-taskbar hints to a known X11 window ID on Linux.
#[cfg(target_os = "linux")]
#[allow(dead_code)]
pub fn apply_linux_x11_overlay_hints(window_id: u32) -> Result<(), String> {
    linux_bridge::apply_x11_overlay_hints(window_id)
}

// -----------------------------------------------------------------------------
// Shared 4-Label Window Helpers (Theme, Own-HWND Guard, Main Focus)
// -----------------------------------------------------------------------------

/// Applies `theme` across every currently instantiated window in [`ALL_WINDOW_LABELS`]
/// (`main`, `quick-overlay`, `ambient-hud`, `shelf-popover`).
pub fn apply_theme_to_all_windows(app: &AppHandle, theme: Option<WindowTheme>) {
    for label in ALL_WINDOW_LABELS {
        if let Some(win) = app.get_webview_window(label) {
            let _ = win.set_theme(theme);
        }
    }
}

/// Updates the theme stored in `runtime` (so newly created lazy windows inherit it) and applies
/// it immediately to all live windows in [`ALL_WINDOW_LABELS`].
pub fn apply_theme_to_all_windows_with_runtime(
    app: &AppHandle,
    runtime: &OverlayRuntimeState,
    theme: Option<WindowTheme>,
) {
    runtime.set_theme(theme);
    apply_theme_to_all_windows(app, theme);
}

/// Returns `true` if `hwnd` belongs to any live Tauri WebView window listed in `labels`.
#[cfg(windows)]
pub fn is_own_window_hwnd_for_labels(app: &AppHandle, hwnd: isize, labels: &[&str]) -> bool {
    if hwnd == 0 {
        return false;
    }
    for &label in labels {
        if let Some(w) = app.get_webview_window(label) {
            if w.hwnd().ok().map(|h| h.0 as isize) == Some(hwnd) {
                return true;
            }
        }
    }
    false
}

/// Returns `true` if `hwnd` belongs to a UniSync window in [`ALL_WINDOW_LABELS`].
#[cfg(windows)]
pub fn is_own_window_hwnd(app: &AppHandle, hwnd: isize) -> bool {
    is_own_window_hwnd_for_labels(app, hwnd, &ALL_WINDOW_LABELS)
}

/// Unhides, unminimizes, and focuses the Main Split Studio (`main`) window, optionally emitting
/// `"unisync://focus-main-item"` with `{ itemId }` so the UI highlights and inspects a clip.
pub fn focus_main_window(app: &AppHandle, item_id: Option<&str>) -> Result<(), String> {
    let win = app
        .get_webview_window(MAIN_WINDOW_LABEL)
        .ok_or_else(|| "main window is not available".to_string())?;
    let _ = win.unminimize();
    let _ = win.show();
    let _ = win.set_focus();
    if let Some(id) = item_id {
        let _ = app.emit(EVENT_FOCUS_MAIN_ITEM, serde_json::json!({ "itemId": id }));
    }
    Ok(())
}

// -----------------------------------------------------------------------------
// Window 2: Pre-Warmed `quick-overlay` (<4ms Copied Stack <-> Quick Shelf)
// -----------------------------------------------------------------------------

fn build_quick_overlay_window(
    app: &AppHandle,
    runtime: &OverlayRuntimeState,
    label: &str,
) -> Result<WebviewWindow, String> {
    let win = WebviewWindowBuilder::new(
        app,
        label,
        WebviewUrl::App(format!("index.html?window={label}").into()),
    )
    .title("UniSync Quick Overlay")
    .inner_size(STACK_DEFAULT_WIDTH_LOGICAL, STACK_MAX_IDLE_HEIGHT_LOGICAL)
    .resizable(false)
    .decorations(false)
    .transparent(true)
    .shadow(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .focused(false)
    .visible(false)
    .initialization_script(transparent_window_init_script(QUICK_OVERLAY_LABEL))
    .build()
    .map_err(|e| format!("failed creating {label} window: {e}"))?;

    let _ = win.set_theme(runtime.current_theme());
    #[cfg(target_os = "windows")]
    windows_bridge::configure_quick_overlay(&win);
    #[cfg(target_os = "macos")]
    macos_bridge::configure_key_panel(&win);

    Ok(win)
}

/// Pre-warms the SINGLE hidden `quick-overlay` WebView during desktop startup (`CD-12`) so both
/// Quick Copied Stack and Quick Shelf summon instantaneously (`<4ms` mode swap).
pub fn prewarm_quick_overlay(
    app: &AppHandle,
    runtime: &OverlayRuntimeState,
) -> Result<(), String> {
    if app.get_webview_window(QUICK_OVERLAY_LABEL).is_some() {
        return Ok(());
    }
    let _ = build_quick_overlay_window(app, runtime, QUICK_OVERLAY_LABEL)?;
    info!("pre-warmed {QUICK_OVERLAY_LABEL} webview window (CD-12)");
    Ok(())
}

fn position_quick_overlay(
    win: &WebviewWindow,
    runtime: &OverlayRuntimeState,
    mode: OverlayMode,
    anchor: AnchorRect,
    override_work_area: Option<WorkAreaRect>,
) -> Option<PeekSide> {
    let space = native_coord_space();
    let mut monitors = collect_monitor_work_areas(win, space);
    if let Some(work_area) = override_work_area {
        monitors.insert(0, work_area);
    }
    if monitors.is_empty() {
        return None;
    }

    match mode {
        OverlayMode::Stack => {
            let placement = resolve_monitor_and_place_stack(
                anchor,
                &monitors,
                STACK_DEFAULT_WIDTH_LOGICAL,
                STACK_MAX_IDLE_HEIGHT_LOGICAL,
            )?;
            apply_native_window_bounds(
                win,
                placement.x,
                placement.y,
                placement.width,
                placement.height,
                space,
            );
            let peek_side = placement.peek_side;
            *lock_unpoisoned(&runtime.last_stack_placement) = Some(placement);
            Some(peek_side)
        }
        OverlayMode::Shelf => {
            let cursor_pos = match anchor.source {
                AnchorSource::TextCaret | AnchorSource::MousePointer => (anchor.x, anchor.y),
                AnchorSource::ActiveWindowCenter => (
                    anchor.x.saturating_add(anchor.width / 2),
                    anchor.y.saturating_add(anchor.height / 2),
                ),
                AnchorSource::MonitorCenter => monitors[0].center(),
            };
            let placement = compute_shelf_placement(cursor_pos, &monitors, space, true, 6)?;
            apply_native_window_bounds(
                win,
                placement.x,
                placement.y,
                placement.width,
                placement.height,
                space,
            );
            None
        }
    }
}

// Window creation and positioning may race with a hide. Check at presentation time,
// including after native calls which can re-enter the event loop.
fn show_unless_hidden(hidden: &AtomicBool, show: impl FnOnce(), dismiss: impl FnOnce()) -> bool {
    if !hidden.load(Ordering::Acquire) {
        show();
        if !hidden.load(Ordering::Acquire) {
            return true;
        }
    }
    dismiss();
    false
}

fn present_overlay(
    app: &AppHandle,
    runtime: &OverlayRuntimeState,
    win: WebviewWindow,
    after_show: impl FnOnce(&AppHandle) + Send + 'static,
) -> Result<(), String> {
    let hidden = Arc::clone(&runtime.content_hidden);
    app.run_on_main_thread(move || {
        if show_overlay_now(&win, &hidden) {
            after_show(win.app_handle());
        }
    })
    .map_err(|err| err.to_string())
}

fn dismiss_overlay(win: &WebviewWindow) {
    #[cfg(target_os = "macos")]
    macos_bridge::dismiss(win);
    #[cfg(not(target_os = "macos"))]
    let _ = win.hide();
}

fn show_overlay_now(win: &WebviewWindow, hidden: &AtomicBool) -> bool {
    let passive = win.label() == AMBIENT_HUD_LABEL;
    show_unless_hidden(
        hidden,
        || {
            #[cfg(target_os = "macos")]
            if passive {
                macos_bridge::summon_hud_panel(win);
            } else {
                macos_bridge::summon_key_panel(win);
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = win.show();
                if !passive {
                    let _ = win.set_focus();
                }
            }
        },
        || dismiss_overlay(win),
    )
}

/// Whether macOS still has to allow UniSync to paste. Never asks; other systems have no such setting.
fn needs_paste_permission() -> Option<bool> {
    #[cfg(target_os = "macos")]
    return Some(!unisync_platform_macos::is_accessibility_trusted(false));
    #[cfg(not(target_os = "macos"))]
    None
}

struct QuickOverlayRequest {
    id: u64,
    payload: OverlayOpenPayload,
    anchor: Option<(AnchorRect, Option<WorkAreaRect>)>,
    target: TargetAppContext,
    switching: bool,
}

fn queue_quick_overlay(app: &AppHandle, request: QuickOverlayRequest) -> Result<(), String> {
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let state = handle.state::<Arc<crate::AppState>>();
        let runtime = &state.overlays;
        if runtime.content_hidden()
            || lock_unpoisoned(&runtime.work_presentation).next_id != request.id
        {
            return;
        }
        let spaces = spaces_state_to_dto(state.engine.get_spaces_state());
        let (label, other) = if spaces.work_safe {
            (WORK_OVERLAY_LABEL, QUICK_OVERLAY_LABEL)
        } else {
            (QUICK_OVERLAY_LABEL, WORK_OVERLAY_LABEL)
        };
        if let Some(window) = handle.get_webview_window(other) {
            // A paste still running there must not close or reopen anything once it finishes.
            dispatch_window_event(&window, EVENT_OVERLAY_REPLACED, &());
            if window.is_visible().unwrap_or(true) {
                dismiss_overlay(&window);
            }
        }
        let Some(win) = handle.get_webview_window(label) else {
            // WebView2 creation must start off the UI thread. Recheck the request and policy
            // on the main thread when the initially hidden window is available.
            tauri::async_runtime::spawn_blocking(move || {
                let state = handle.state::<Arc<crate::AppState>>();
                let runtime = &state.overlays;
                let result = {
                    let _creating = lock_unpoisoned(&runtime.quick_window_creation);
                    if lock_unpoisoned(&runtime.work_presentation).next_id != request.id {
                        return;
                    }
                    if handle.get_webview_window(label).is_some() {
                        Ok(())
                    } else {
                        build_quick_overlay_window(&handle, runtime, label).map(|_| ())
                    }
                };
                if let Err(error) = result.and_then(|()| queue_quick_overlay(&handle, request)) {
                    tracing::warn!("failed opening quick overlay: {error}");
                }
            });
            return;
        };
        let QuickOverlayRequest {
            id,
            mut payload,
            anchor,
            target,
            switching,
        } = request;
        payload.spaces = Some(spaces);
        if label == WORK_OVERLAY_LABEL && !switching {
            // Keep the window out until the current session is committed in the Work-only page.
            // A mode switch stays on screen: this window only ever holds Work clips, and hiding it
            // would make every switch blink and hand the keyboard to another app.
            dismiss_overlay(&win);
        }
        if !switching {
            let _ = win.set_theme(runtime.current_theme());
            #[cfg(target_os = "windows")]
            windows_bridge::configure_quick_overlay(&win);
            #[cfg(target_os = "macos")]
            macos_bridge::configure_key_panel(&win);
        }

        if let Some(peek_side) = anchor.and_then(|(anchor, area)| {
            position_quick_overlay(&win, runtime, payload.mode, anchor, area)
        }) {
            payload.peek_side.get_or_insert(peek_side);
        }
        *lock_unpoisoned(&runtime.active_quick_overlay) = (label, payload.mode);
        if label == WORK_OVERLAY_LABEL {
            let request = lock_unpoisoned(&runtime.work_presentation).prepare(
                id,
                payload,
                &target,
                Instant::now(),
            );
            if let Some(request) = request {
                dispatch_window_event(&win, EVENT_WORK_OVERLAY_OPEN, &request);
            }
            return;
        }
        if lock_unpoisoned(&runtime.work_presentation).next_id != id {
            return;
        }
        if switching {
            let _ = handle.emit_to(QUICK_OVERLAY_LABEL, EVENT_OVERLAY_OPEN, &payload);
        } else if let Some(spaces) = &payload.spaces {
            let _ = handle.emit_to(QUICK_OVERLAY_LABEL, EVENT_SPACES_CHANGED, spaces);
        }
        // Hold the Spaces read lock only across native presentation. A concurrent Work Safe
        // enable (including a remote one) cannot commit between checking the policy and showing.
        let shown = state
            .engine
            .present_without_work_safe(|| show_overlay_now(&win, &runtime.content_hidden));
        if shown.is_none() {
            dismiss_overlay(&win);
        }
        if shown == Some(true) && !switching {
            #[cfg(target_os = "linux")]
            linux_bridge::configure_active_x11_overlay(target.linux_x11_window_id);
            let _ = handle.emit(EVENT_OVERLAY_OPEN, &payload);
        }
    })
    .map_err(|err| err.to_string())
}

/// The page subscribes first, then reads here so a first open sent during startup is replayed.
pub fn pending_work_overlay(runtime: &OverlayRuntimeState) -> Option<WorkOverlayOpen> {
    lock_unpoisoned(&runtime.work_presentation)
        .pending(Instant::now())
        .map(|open| open.request.clone())
}

pub fn acknowledge_work_overlay(win: WebviewWindow, id: u64) -> Result<(), String> {
    let handle = win.app_handle().clone();
    handle
        .clone()
        .run_on_main_thread(move || {
            let state = handle.state::<Arc<crate::AppState>>();
            let runtime = &state.overlays;
            let pending =
                lock_unpoisoned(&runtime.work_presentation).acknowledge(id, Instant::now());
            if let Some(_open) = pending.filter(|_| state.engine.get_spaces_state().work_safe) {
                if show_overlay_now(&win, &runtime.content_hidden) {
                    #[cfg(target_os = "linux")]
                    linux_bridge::configure_active_x11_overlay(_open.linux_x11_window_id);
                }
            }
        })
        .map_err(|err| err.to_string())
}

/// Summons the pre-warmed `quick-overlay` window in either `"stack"` (Copied Stack) or `"shelf"`
/// (Quick Shelf) mode, capturing the active external app + caret/cursor anchor, positioning via
/// `positioning.rs`, and emitting `"unisync://overlay-open"`.
pub fn open_quick_overlay(
    app: &AppHandle,
    runtime: &OverlayRuntimeState,
    mut payload: OverlayOpenPayload,
) -> Result<(), String> {
    // Never show the previous frame of a pre-warmed WebView while hidden.
    if runtime.content_hidden() {
        hide_quick_overlay(app, runtime);
        return focus_main_window(app, None);
    }
    let initial_target = crate::paste_target::capture_external();
    let summon = capture_platform_summon(app);
    let paste_target =
        initial_target.filter(|target| crate::paste_target::capture_external() == Some(*target));
    *lock_unpoisoned(&runtime.paste_target) = paste_target;
    *lock_unpoisoned(&runtime.summon_anchor) = Some((summon.anchor, summon.override_work_area));
    let mut captured_target = summon.target.unwrap_or_default();
    captured_target.can_auto_paste &= paste_target.is_some();
    runtime.set_last_target(captured_target);
    let target = runtime.last_target();

    if payload.target_app_name.is_none() {
        payload.target_app_name = target.app_name.clone();
    }
    if payload.target_app_id.is_none() {
        payload.target_app_id = target.app_id.clone();
    }
    if payload.target_is_elevated.is_none() {
        payload.target_is_elevated = Some(target.is_elevated);
    }
    if payload.can_auto_paste.is_none() {
        payload.can_auto_paste = Some(target.can_auto_paste);
    }
    payload.needs_paste_permission = needs_paste_permission();

    let id = lock_unpoisoned(&runtime.work_presentation).begin();
    queue_quick_overlay(
        app,
        QuickOverlayRequest {
            id,
            payload,
            anchor: Some((summon.anchor, summon.override_work_area)),
            target,
            switching: false,
        },
    )
}

/// Performs a `<4ms` in-place surface swap between Copied Stack and Quick Shelf inside the SAME
/// pre-warmed `quick-overlay` WebView while preserving the captured external target application.
pub fn switch_quick_overlay_mode(
    app: &AppHandle,
    runtime: &OverlayRuntimeState,
    mode: OverlayMode,
    partial: Option<OverlayOpenPartialPayload>,
) -> Result<(), String> {
    if runtime.content_hidden() {
        return open_quick_overlay(app, runtime, OverlayOpenPayload::for_mode(mode));
    }
    let partial = partial.unwrap_or_default();
    let target = runtime.last_target();
    let anchor = *lock_unpoisoned(&runtime.summon_anchor);

    let payload = OverlayOpenPayload {
        mode,
        target_app_name: partial.target_app_name.or_else(|| target.app_name.clone()),
        target_app_id: partial.target_app_id.or_else(|| target.app_id.clone()),
        target_is_elevated: partial.target_is_elevated.or(Some(target.is_elevated)),
        can_auto_paste: partial.can_auto_paste.or(Some(target.can_auto_paste)),
        needs_paste_permission: needs_paste_permission(),
        initial_query: partial.initial_query,
        initial_device_id: partial.initial_device_id,
        initial_space: partial.initial_space,
        peek_side: partial.peek_side,
        spaces: None,
        privacy_veil: partial.privacy_veil,
    };

    let id = lock_unpoisoned(&runtime.work_presentation).begin();
    queue_quick_overlay(
        app,
        QuickOverlayRequest {
            id,
            payload,
            anchor,
            target,
            switching: true,
        },
    )
}

/// Dynamically shrinks/grows an open Copied Stack (preserving its caret-pinned vertical edge)
/// and optionally expands the `260px` Mini-Peek sidecar wing.
#[allow(dead_code)]
pub fn resize_quick_overlay_stack(
    win: &WebviewWindow,
    runtime: &OverlayRuntimeState,
    new_logical_height: f64,
    peek_open: bool,
) -> Result<(), String> {
    if *lock_unpoisoned(&runtime.active_quick_overlay) != (win.label(), OverlayMode::Stack) {
        return Ok(());
    }
    let Some(current) = *lock_unpoisoned(&runtime.last_stack_placement) else {
        return Ok(());
    };
    let space = native_coord_space();
    let monitors = collect_monitor_work_areas(win, space);
    let Some(work_area) = monitors
        .iter()
        .find(|m| m.contains_point(current.x, current.y))
        .copied()
        .or_else(|| monitors.first().copied())
    else {
        return Ok(());
    };

    let updated = preserve_vertical_edge(&current, work_area, new_logical_height, space);
    *lock_unpoisoned(&runtime.last_stack_placement) = Some(updated);

    if peek_open {
        let peek = compute_peek_placement(&updated, work_area, PEEK_DEFAULT_WIDTH_LOGICAL, space);
        apply_native_window_bounds(
            win,
            peek.expanded_x,
            peek.expanded_y,
            peek.expanded_width,
            peek.expanded_height,
            space,
        );
    } else {
        apply_native_window_bounds(
            win,
            updated.x,
            updated.y,
            updated.width,
            updated.height,
            space,
        );
    }
    Ok(())
}

/// Hides the pre-warmed `quick-overlay` window without destroying its warm WebView cache.
pub fn hide_quick_overlay(app: &AppHandle, runtime: &OverlayRuntimeState) {
    lock_unpoisoned(&runtime.work_presentation).begin();
    *lock_unpoisoned(&runtime.paste_target) = None;
    *lock_unpoisoned(&runtime.summon_anchor) = None;
    runtime.set_last_target(TargetAppContext::default());
    for label in QUICK_OVERLAY_LABELS {
        if let Some(win) = app.get_webview_window(label) {
            dismiss_overlay(&win);
        }
    }
}

// -----------------------------------------------------------------------------
// Ephemeral Auto-GC Scheduler Helper (60s `ambient-hud` / 15s `shelf-popover`)
// -----------------------------------------------------------------------------

/// Cancels any pending auto-GC countdown by advancing `generation`.
pub fn cancel_auto_gc_generation(generation: &AtomicU64) -> u64 {
    generation.fetch_add(1, Ordering::AcqRel) + 1
}

/// Schedules an async callback `on_expire` after `ttl` if `generation` still equals `token`.
#[allow(dead_code)]
pub fn spawn_guarded_auto_gc<F>(
    generation: Arc<AtomicU64>,
    ttl: Duration,
    on_expire: F,
) -> (u64, tokio::task::JoinHandle<bool>)
where
    F: FnOnce() + Send + 'static,
{
    let token = generation.fetch_add(1, Ordering::AcqRel) + 1;
    let handle = tokio::spawn(async move {
        tokio::time::sleep(ttl).await;
        if generation.load(Ordering::Acquire) == token {
            on_expire();
            true
        } else {
            false
        }
    });
    (token, handle)
}

fn schedule_webview_auto_gc(
    app: &AppHandle,
    label: &'static str,
    generation: &Arc<AtomicU64>,
    ttl: Duration,
) {
    let token = generation.fetch_add(1, Ordering::AcqRel) + 1;
    let gen_clone = Arc::clone(generation);
    let app_clone = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(ttl).await;
        if gen_clone.load(Ordering::Acquire) != token {
            return;
        }
        if let Some(win) = app_clone.get_webview_window(label) {
            if !win.is_visible().unwrap_or(false) {
                debug!(
                    window = label,
                    ttl_secs = ttl.as_secs(),
                    "auto-GC destroying idle auxiliary WebView to reclaim memory"
                );
                let _ = win.destroy();
            }
        }
    });
}

// -----------------------------------------------------------------------------
// Window 3: Lazy Non-Activating `ambient-hud` + 60s Auto-GC
// -----------------------------------------------------------------------------

fn build_ambient_hud_window(
    app: &AppHandle,
    runtime: &OverlayRuntimeState,
    logical_height: f64,
) -> Result<WebviewWindow, String> {
    runtime
        .ambient_hud_page_loaded
        .store(false, Ordering::Release);
    let win = WebviewWindowBuilder::new(
        app,
        AMBIENT_HUD_LABEL,
        WebviewUrl::App("index.html?window=ambient-hud".into()),
    )
    .title("UniSync Ambient HUD")
    .inner_size(
        crate::positioning::AMBIENT_HUD_WIDTH_LOGICAL,
        logical_height,
    )
    .resizable(false)
    .decorations(false)
    .transparent(true)
    .shadow(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .focused(false)
    .visible(false)
    .initialization_script(transparent_window_init_script(AMBIENT_HUD_LABEL))
    .on_page_load(|window, load| {
        if load.event() == tauri::webview::PageLoadEvent::Finished {
            if let Some(state) = window.app_handle().try_state::<Arc<crate::AppState>>() {
                state
                    .overlays
                    .ambient_hud_page_loaded
                    .store(true, Ordering::Release);
                state.request_ambient_hud_sync();
            }
        }
    })
    .build()
    .map_err(|e| format!("failed creating {AMBIENT_HUD_LABEL} window: {e}"))?;

    let _ = win.set_theme(runtime.current_theme());
    #[cfg(target_os = "windows")]
    windows_bridge::configure_passive_hud(&win);
    #[cfg(target_os = "macos")]
    macos_bridge::configure_hud_panel(&win);

    Ok(win)
}

fn position_ambient_hud(win: &WebviewWindow, logical_height: f64) {
    let space = native_coord_space();
    let monitors = collect_monitor_work_areas(win, space);
    let Some(primary) = monitors
        .iter()
        .find(|m| m.is_primary)
        .copied()
        .or_else(|| monitors.first().copied())
    else {
        return;
    };
    let rect: OverlayWindowRect = compute_ambient_hud_placement(primary, logical_height, space);
    apply_native_window_bounds(win, rect.x, rect.y, rect.width, rect.height, space);
}

/// Grows the pop-up cards' window to the height its page measured, so an opened card is not cut
/// off. It never shrinks below the estimate, which leaves room for the queue's menu.
pub fn resize_ambient_hud(app: &AppHandle, runtime: &OverlayRuntimeState, measured: f64) {
    let logical_h = {
        let mut heights = lock_unpoisoned(&runtime.ambient_hud_heights);
        heights.1 = measured;
        heights.0.max(heights.1)
    };
    if let Some(win) = app.get_webview_window(AMBIENT_HUD_LABEL) {
        if win.is_visible().unwrap_or(false) {
            position_ambient_hud(&win, logical_h);
        }
    }
}

/// Lazily instantiates (if needed), positions on the right edge without stealing focus, shows
/// `ambient-hud`, cancels any pending `60s` auto-GC countdown, and emits `"unisync://ambient-hud"`.
pub fn show_ambient_hud(
    app: &AppHandle,
    runtime: &OverlayRuntimeState,
    state: &AmbientHudStateDto,
) -> Result<(), String> {
    if runtime.content_hidden() || state.privacy_veil {
        hide_ambient_hud(app, runtime);
        return Ok(());
    }
    runtime
        .ambient_hud_gc_pending
        .store(false, Ordering::Release);
    cancel_auto_gc_generation(&runtime.ambient_hud_gc_gen);
    let logical_h = {
        let mut heights = lock_unpoisoned(&runtime.ambient_hud_heights);
        heights.0 = state.estimated_logical_height();
        heights.0.max(heights.1)
    };

    let win = match app.get_webview_window(AMBIENT_HUD_LABEL) {
        Some(existing) => existing,
        None => build_ambient_hud_window(app, runtime, logical_h)?,
    };
    if !runtime.ambient_hud_page_loaded.load(Ordering::Acquire) {
        return Ok(());
    }

    let _ = win.set_theme(runtime.current_theme());
    position_ambient_hud(&win, logical_h);

    #[cfg(target_os = "windows")]
    windows_bridge::configure_passive_hud(&win);
    #[cfg(target_os = "macos")]
    macos_bridge::configure_hud_panel(&win);

    let event = state.clone();
    present_overlay(app, runtime, win, move |app| {
        if let Some(hud) = app.get_webview_window(AMBIENT_HUD_LABEL) {
            dispatch_window_event(&hud, EVENT_AMBIENT_HUD, &event);
        }
    })
}

/// Pushes an updated [`AmbientHudStateDto`] to `ambient-hud`. Automatically shows the HUD when
/// any satellite is active, or hides it (starting the `60s` auto-GC timer) when completely empty.
pub fn update_ambient_hud(
    app: &AppHandle,
    runtime: &OverlayRuntimeState,
    state: &AmbientHudStateDto,
) -> Result<(), String> {
    // A HUD refresh may already have been queued before the user hid content.
    if runtime.content_hidden() || state.privacy_veil {
        hide_ambient_hud(app, runtime);
        return Ok(());
    }
    if state.has_visible_content() {
        show_ambient_hud(app, runtime, state)
    } else {
        if let Some(hud) = app.get_webview_window(AMBIENT_HUD_LABEL) {
            dispatch_window_event(&hud, EVENT_AMBIENT_HUD, state);
        }
        hide_ambient_hud(app, runtime);
        Ok(())
    }
}

/// Hides `ambient-hud` and schedules its **`60s` auto-GC** background task so the WebView is
/// destroyed if it remains hidden/idle for 60 seconds (`CD-12`).
pub fn hide_ambient_hud(app: &AppHandle, runtime: &OverlayRuntimeState) {
    lock_unpoisoned(&runtime.ambient_hud_heights).1 = 0.0;
    if let Some(win) = app.get_webview_window(AMBIENT_HUD_LABEL) {
        if runtime.ambient_hud_gc_pending.swap(true, Ordering::AcqRel) {
            return;
        }
        #[cfg(target_os = "macos")]
        macos_bridge::dismiss(&win);
        #[cfg(not(target_os = "macos"))]
        let _ = win.hide();
        schedule_webview_auto_gc(
            app,
            AMBIENT_HUD_LABEL,
            &runtime.ambient_hud_gc_gen,
            AMBIENT_HUD_AUTO_GC_TTL,
        );
    }
}

// -----------------------------------------------------------------------------
// Window 4: Ephemeral `shelf-popover` + 15s Auto-GC
// -----------------------------------------------------------------------------

fn popover_dimensions_for_mode(mode: &ShelfPopoverMode) -> (f64, f64) {
    match mode {
        ShelfPopoverMode::Devices { .. } => (
            SHELF_POPOVER_DEVICES_WIDTH_LOGICAL,
            SHELF_POPOVER_DEVICES_HEIGHT_LOGICAL,
        ),
        ShelfPopoverMode::QuickLook { .. } => (
            SHELF_POPOVER_QUICK_LOOK_WIDTH_LOGICAL,
            SHELF_POPOVER_QUICK_LOOK_HEIGHT_LOGICAL,
        ),
    }
}

fn build_shelf_popover_window(
    app: &AppHandle,
    runtime: &OverlayRuntimeState,
    logical_w: f64,
    logical_h: f64,
) -> Result<WebviewWindow, String> {
    let win = WebviewWindowBuilder::new(
        app,
        SHELF_POPOVER_LABEL,
        WebviewUrl::App("index.html?window=shelf-popover".into()),
    )
    .title("UniSync Shelf Popover")
    .inner_size(logical_w, logical_h)
    .resizable(false)
    .decorations(false)
    .transparent(true)
    .shadow(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .focused(false)
    .visible(false)
    .initialization_script(transparent_window_init_script(SHELF_POPOVER_LABEL))
    .build()
    .map_err(|e| format!("failed creating {SHELF_POPOVER_LABEL} window: {e}"))?;

    let _ = win.set_theme(runtime.current_theme());
    #[cfg(target_os = "windows")]
    windows_bridge::configure_quick_overlay(&win);
    #[cfg(target_os = "macos")]
    macos_bridge::configure_key_panel(&win);

    Ok(win)
}

/// Opens the ephemeral `shelf-popover` window (`+N` Devices overflow picker or `<= 420×340`
/// read-only Quick Look), cancels any pending `15s` auto-GC timer, positions above `anchor_rect`,
/// and emits `"unisync://shelf-popover"`.
pub fn open_shelf_popover(
    app: &AppHandle,
    runtime: &OverlayRuntimeState,
    mode: &ShelfPopoverMode,
    anchor_rect: Option<ShelfPopoverAnchorRect>,
) -> Result<(), String> {
    if runtime.content_hidden() {
        hide_shelf_popover(app, runtime);
        return Err("Show content in UniSync first".into());
    }
    cancel_auto_gc_generation(&runtime.shelf_popover_gc_gen);
    let (logical_w, logical_h) = popover_dimensions_for_mode(mode);

    let win = match app.get_webview_window(SHELF_POPOVER_LABEL) {
        Some(existing) => existing,
        None => build_shelf_popover_window(app, runtime, logical_w, logical_h)?,
    };

    let _ = win.set_theme(runtime.current_theme());
    let space = native_coord_space();
    let monitors = collect_monitor_work_areas(&win, space);
    if let Some(work_area) = anchor_rect
        .and_then(|a| {
            let pt = (a.x.round() as i32, a.y.round() as i32);
            monitors.iter().find(|m| m.contains_point(pt.0, pt.1)).copied()
        })
        .or_else(|| monitors.iter().find(|m| m.is_primary).copied())
        .or_else(|| monitors.first().copied())
    {
        let native_anchor = anchor_rect.map(|a| {
            (
                a.x.round() as i32,
                a.y.round() as i32,
                a.width.round() as i32,
                a.height.round() as i32,
            )
        });
        let rect = compute_shelf_popover_placement(
            native_anchor,
            work_area,
            logical_w,
            logical_h,
            space,
        );
        apply_native_window_bounds(&win, rect.x, rect.y, rect.width, rect.height, space);
    }

    #[cfg(target_os = "windows")]
    windows_bridge::configure_quick_overlay(&win);
    #[cfg(target_os = "macos")]
    macos_bridge::configure_key_panel(&win);

    let event = mode.clone();
    present_overlay(app, runtime, win, move |app| {
        let _ = app.emit(EVENT_SHELF_POPOVER, event);
    })
}

/// Hides `shelf-popover` and schedules its **`15s` auto-GC** background task so the WebView is
/// destroyed after 15 seconds idle (`CD-12`).
pub fn hide_shelf_popover(app: &AppHandle, runtime: &OverlayRuntimeState) {
    if let Some(win) = app.get_webview_window(SHELF_POPOVER_LABEL) {
        #[cfg(target_os = "macos")]
        macos_bridge::dismiss(&win);
        #[cfg(not(target_os = "macos"))]
        let _ = win.hide();
        schedule_webview_auto_gc(
            app,
            SHELF_POPOVER_LABEL,
            &runtime.shelf_popover_gc_gen,
            SHELF_POPOVER_AUTO_GC_TTL,
        );
    }
}

// -----------------------------------------------------------------------------
// Drag-Out Staging (`<data_dir>/staging/drag-<batch>/`) & 15m Auto-GC (CD-15)
// -----------------------------------------------------------------------------

fn sanitize_staged_filename(raw: &str, fallback_stem: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(fallback_stem)
        .trim();
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_control()
                || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
            {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches(['.', ' ']);
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        fallback_stem.to_string()
    } else if trimmed.len() > 120 {
        trimmed.chars().take(120).collect()
    } else {
        trimmed.to_string()
    }
}

fn allocate_unique_name(desired: &str, used: &mut HashSet<String>) -> String {
    let lower = desired.to_ascii_lowercase();
    if used.insert(lower) {
        return desired.to_string();
    }
    let (stem, ext) = match desired.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !e.is_empty() => (s, Some(e)),
        _ => (desired, None),
    };
    for idx in 2..=9999u32 {
        let candidate = match ext {
            Some(e) => format!("{stem}-{idx}.{e}"),
            None => format!("{stem}-{idx}"),
        };
        if used.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
    }
    format!("{stem}-{}", Uuid::now_v7().simple())
}

fn create_private_dir(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|e| format!("failed creating staging dir {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// Stages one or more items (files copied, or text/images as
/// materialized files) into `<data_dir>/staging/drag-<batch>/` with a `15m` expiry (`CD-15`).
pub fn stage_items_for_drag(
    data_dir: &Path,
    items: &[DragStageItem],
) -> Result<StagedDragResult, String> {
    let expires_at_ms = now_unix_ms() + (DRAG_STAGING_TTL.as_millis() as i64);
    if items.is_empty() {
        return Ok(StagedDragResult {
            staged_paths: Vec::new(),
            expires_at_ms,
        });
    }

    let staging_root = data_dir.join("staging");
    create_private_dir(&staging_root)?;
    let batch = tempfile::Builder::new()
        .prefix(DRAG_STAGING_BATCH_PREFIX)
        .tempdir_in(staging_root)
        .map_err(|err| format!("Could not create the drag staging folder: {err}"))?;
    let batch_dir = batch.path();

    let mut staged_paths = Vec::with_capacity(items.len());
    let mut used_names = HashSet::with_capacity(items.len());

    for (idx, item) in items.iter().enumerate() {
        let fallback_stem = format!("clip-{}", idx + 1);
        match item {
            DragStageItem::ExistingFile {
                source_path,
                display_name,
                received,
            } => {
                if !source_path.is_file() {
                    return Err(format!(
                        "cannot stage missing or non-file source: {}",
                        source_path.display()
                    ));
                }
                let raw_name = display_name
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| source_path.file_name().and_then(|n| n.to_str()))
                    .unwrap_or(&fallback_stem);
                let safe = sanitize_staged_filename(raw_name, &fallback_stem);
                let unique = allocate_unique_name(&safe, &mut used_names);
                let dest = batch_dir.join(unique);
                fs::copy(source_path, &dest)
                    .map_err(|err| format!("Could not copy the file for dragging: {err}"))?;
                if *received {
                    super::file_actions::mark_received(&dest)
                        .map_err(|err| format!("Could not mark the received file: {err}"))?;
                }
                staged_paths.push(dest.to_string_lossy().to_string());
            }
            DragStageItem::Bytes { filename, bytes } => {
                let safe = sanitize_staged_filename(filename, &format!("{fallback_stem}.bin"));
                let unique = allocate_unique_name(&safe, &mut used_names);
                let dest = batch_dir.join(unique);
                fs::write(&dest, bytes)
                    .map_err(|e| format!("failed writing staged blob '{}': {e}", dest.display()))?;
                staged_paths.push(dest.to_string_lossy().to_string());
            }
            DragStageItem::Text { filename, text } => {
                let safe = sanitize_staged_filename(filename, &format!("{fallback_stem}.txt"));
                let unique = allocate_unique_name(&safe, &mut used_names);
                let dest = batch_dir.join(unique);
                fs::write(&dest, text.as_bytes())
                    .map_err(|e| format!("failed writing staged text '{}': {e}", dest.display()))?;
                staged_paths.push(dest.to_string_lossy().to_string());
            }
        }
    }

    let _ = batch.keep();
    Ok(StagedDragResult {
        staged_paths,
        expires_at_ms,
    })
}

fn latest_dir_mtime(path: &Path) -> Option<SystemTime> {
    let mut newest = fs::symlink_metadata(path).ok()?.modified().ok()?;
    if path.is_dir() {
        if let Ok(entries) = fs::read_dir(path) {
            for child in entries.flatten() {
                if let Ok(meta) = child.metadata() {
                    if let Ok(modified) = meta.modified() {
                        if modified > newest {
                            newest = modified;
                        }
                    }
                }
            }
        }
    }
    Some(newest)
}

/// Removes expired `drag-*` staging batches inside `<data_dir>/staging/` older than `ttl`
/// (default [`DRAG_STAGING_TTL`] = `15m`) without disturbing non-drag 24h file staging bundles.
pub fn prune_expired_drag_staging(data_dir: &Path, ttl: Duration) -> usize {
    let staging_root = data_dir.join("staging");
    let Ok(entries) = fs::read_dir(&staging_root) else {
        return 0;
    };
    let now = SystemTime::now();
    let mut removed = 0usize;

    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if !name_str.starts_with(DRAG_STAGING_BATCH_PREFIX) {
            continue;
        }
        let path = entry.path();
        let latest = latest_dir_mtime(&path).unwrap_or(SystemTime::UNIX_EPOCH);
        let age = now.duration_since(latest).unwrap_or_default();
        if age >= ttl {
            let ok = if path.is_dir() {
                fs::remove_dir_all(&path).is_ok()
            } else {
                fs::remove_file(&path).is_ok()
            };
            if ok {
                removed += 1;
            }
        }
    }
    removed
}

/// Spawns the periodic background task that sweeps `<data_dir>/staging/drag-*` every 5 minutes
/// using the `15m` [`DRAG_STAGING_TTL`] (`CD-15`).
pub fn spawn_drag_staging_gc_task(data_dir: PathBuf) -> tauri::async_runtime::JoinHandle<()> {
    tauri::async_runtime::spawn(async move {
        loop {
            let root = data_dir.clone();
            let pruned = tokio::task::spawn_blocking(move || {
                prune_expired_drag_staging(&root, DRAG_STAGING_TTL)
            })
            .await
            .unwrap_or(0);
            if pruned > 0 {
                info!("pruned {pruned} expired 15m drag-staging batch(es)");
            }
            tokio::time::sleep(DRAG_STAGING_GC_INTERVAL).await;
        }
    })
}

// -----------------------------------------------------------------------------
// Wayland / CLI `owner_ipc` Overlay Triggers
// -----------------------------------------------------------------------------

/// Parsed CLI / `owner_ipc` / `WakeListener` trigger action for Linux Wayland compositor
/// keybindings (`unisync-cli` -> desktop owner) plus full legacy main-window command compatibility.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OwnerIpcOverlayAction {
    /// Summon Quick Copied Stack (`"stack"` / `"copied-stack"`).
    OpenCopiedStack,
    /// Summon bottom-docked Quick Shelf (`"shelf"` / `"quick-shelf"`).
    OpenQuickShelf,
    /// Trigger zero-focus sequential Paste Next (`"paste-next"`).
    PasteStackNext,
    /// Show Main Split Studio (`"show"`).
    ShowMain,
    /// Toggle Main Split Studio visibility (`"toggle"`).
    ToggleMain,
    /// Show Main Split Studio navigated to a specific sub-surface (`"send"`, `"circle"`, `"settings"`).
    OpenPage(String),
}

impl OwnerIpcOverlayAction {
    /// Parses a trimmed, case-insensitive `owner_ipc` / wake command string into an action.
    ///
    /// Supports new v5.1 overlay triggers (`"stack"`, `"shelf"`, `"paste-next"`) alongside all
    /// existing v0.7.1 desktop commands (`"show"`, `"toggle"`, `"send"`, `"circle"`, `"settings"`).
    pub fn parse(raw: &str) -> Option<Self> {
        let norm = raw.trim().to_ascii_lowercase();
        let stripped = norm.strip_prefix("overlay:").unwrap_or(&norm);
        match stripped {
            "stack" | "copied-stack" | "copied_stack" => Some(Self::OpenCopiedStack),
            "shelf" | "quick-shelf" | "quick_shelf" => Some(Self::OpenQuickShelf),
            "paste-next" | "paste_next" | "stack-next" | "stack_next" => Some(Self::PasteStackNext),
            "show" => Some(Self::ShowMain),
            "toggle" => Some(Self::ToggleMain),
            "send" | "circle" | "settings" => Some(Self::OpenPage(stripped.to_string())),
            _ => None,
        }
    }

    /// Returns the canonical command token for this action.
    pub fn as_command_str(&self) -> &str {
        match self {
            Self::OpenCopiedStack => "stack",
            Self::OpenQuickShelf => "shelf",
            Self::PasteStackNext => "paste-next",
            Self::ShowMain => "show",
            Self::ToggleMain => "toggle",
            Self::OpenPage(page) => page.as_str(),
        }
    }
}

/// Dispatches a parsed [`OwnerIpcOverlayAction`] onto the overlay runtime, delegating main-window
/// navigation (`show`/`toggle`/`send`/`circle`/`settings`) and `paste-next` execution to caller hooks.
pub fn dispatch_owner_ipc_overlay_action<FMain, FPaste>(
    app: &AppHandle,
    runtime: &OverlayRuntimeState,
    action: OwnerIpcOverlayAction,
    on_main: FMain,
    on_paste_next: FPaste,
) -> Result<(), String>
where
    FMain: FnOnce(&AppHandle, OwnerIpcOverlayAction),
    FPaste: FnOnce(&AppHandle) -> Result<(), String>,
{
    match action {
        OwnerIpcOverlayAction::OpenCopiedStack => open_quick_overlay(
            app,
            runtime,
            OverlayOpenPayload::for_mode(OverlayMode::Stack),
        ),
        OwnerIpcOverlayAction::OpenQuickShelf => open_quick_overlay(
            app,
            runtime,
            OverlayOpenPayload::for_mode(OverlayMode::Shelf),
        ),
        OwnerIpcOverlayAction::PasteStackNext => on_paste_next(app),
        other @ (OwnerIpcOverlayAction::ShowMain
        | OwnerIpcOverlayAction::ToggleMain
        | OwnerIpcOverlayAction::OpenPage(_)) => {
            on_main(app, other);
            Ok(())
        }
    }
}

// -----------------------------------------------------------------------------
// Paste Stack Integration Helpers
// -----------------------------------------------------------------------------

/// Emits `"unisync://paste-stack-changed"` with the latest frontend-exact [`PasteStackStateDto`].
pub fn emit_paste_stack_changed(app: &AppHandle, state_dto: &PasteStackStateDto) {
    for label in [
        MAIN_WINDOW_LABEL,
        QUICK_OVERLAY_LABEL,
        WORK_OVERLAY_LABEL,
        AMBIENT_HUD_LABEL,
    ] {
        if let Some(window) = app.get_webview_window(label) {
            if label == MAIN_WINDOW_LABEL || window.is_visible().unwrap_or(false) {
                dispatch_window_event(&window, EVENT_PASTE_STACK_CHANGED, state_dto);
            }
        }
    }
}

/// Deliver through the window's existing DOM listener. Tauri's app event API delivers targeted
/// events to listeners registered with `EventTarget::Any` in other webviews too.
fn dispatch_window_event(window: &WebviewWindow, event: &str, payload: &impl Serialize) {
    let Ok(event) = serde_json::to_string(event) else {
        return;
    };
    let Ok(payload) = serde_json::to_string(payload) else {
        return;
    };
    let Ok(payload) = serde_json::to_string(&payload) else {
        return;
    };
    let _ = window.eval(format!(
        "window.dispatchEvent(new CustomEvent({event}, {{ detail: JSON.parse({payload}) }}));"
    ));
}

/// Enqueues a [`PasteRecord`] into `runtime`'s Paste Stack and returns the updated [`PasteStackStateDto`].
pub fn enqueue_record_into_paste_stack(
    runtime: &OverlayRuntimeState,
    record: &PasteRecord,
    origin_device_name: impl Into<String>,
    is_concealed: bool,
) -> Result<PasteStackStateDto, String> {
    let now = now_unix_ms();
    let (entry, meta) = paste_entry_from_record(record, origin_device_name, now, is_concealed);
    runtime.with_paste_stack(|stack| {
        runtime.require_visible_content()?;
        let _ = stack.enqueue_with_meta(entry, meta, now);
        Ok(stack.to_state_dto(now))
    })
}

/// Loads a batch of `(PasteRecord, origin_device_name, is_concealed)` tuples into `runtime`'s
/// Paste Stack in `mode` (replacing the legacy `920ms` `paste_sequential` sleep loop per `CD-07`).
pub fn load_records_into_paste_stack<I>(
    runtime: &OverlayRuntimeState,
    mode: PasteStackMode,
    records: I,
) -> Result<PasteStackStateDto, String>
where
    I: IntoIterator<Item = (PasteRecord, String, bool)>,
{
    let now = now_unix_ms();
    let batch: Vec<(PasteStackEntry, PasteStackItemMeta)> = records
        .into_iter()
        .map(|(rec, dev, concealed)| paste_entry_from_record(&rec, dev, now, concealed))
        .collect();
    runtime.with_paste_stack(|stack| {
        runtime.require_visible_content()?;
        stack.set_mode(mode);
        let _ = stack.load_batch_with_meta(batch, now);
        Ok(stack.to_state_dto(now))
    })
}

#[cfg(test)]
/// Pops the next valid item from `runtime`'s Paste Stack and returns `(popped_item_id, result_dto)`.
pub fn pop_next_from_paste_stack(
    runtime: &OverlayRuntimeState,
) -> Result<(Option<Uuid>, PasteStackPopResultDto), String> {
    let now = now_unix_ms();
    runtime.with_paste_stack(|stack| {
        runtime.require_visible_content()?;
        let (outcome, dto) = stack.pop_next_dto(now);
        let popped_id = match outcome {
            crate::paste_stack::PopOutcome::Popped { entry, .. } => Some(entry.item_id),
            crate::paste_stack::PopOutcome::Empty { .. } => None,
        };
        Ok((popped_id, dto))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn hidden_before_or_during_presentation_dismisses_the_window() {
        use std::cell::Cell;

        // A pre-warmed window may already be visible when a queued summon runs.
        let visible = Cell::new(true);
        let hidden = AtomicBool::new(true);
        let dismiss = || visible.set(false);
        assert!(!show_unless_hidden(&hidden, || panic!("unexpected show"), dismiss));
        assert!(!visible.get());

        // A native show can re-enter the event loop and process a hide.
        hidden.store(false, Ordering::Release);
        let show = || {
            hidden.store(true, Ordering::Release);
            visible.set(true);
        };
        assert!(!show_unless_hidden(&hidden, show, dismiss));
        assert!(!visible.get());

        hidden.store(false, Ordering::Release);
        assert!(show_unless_hidden(&hidden, || visible.set(true), dismiss));
        assert!(visible.get());
    }

    #[test]
    fn protected_presentation_waits_for_the_current_page_session() {
        let mut presentation = WorkOverlayPresentation::default();
        let now = Instant::now();
        let id = presentation.begin();
        assert!(presentation.acknowledge(id, now).is_none());
        let request = presentation
            .prepare(
                id,
                OverlayOpenPayload::for_mode(OverlayMode::Stack),
                &TargetAppContext::default(),
                now,
            )
            .unwrap();
        assert_eq!(presentation.pending(now).unwrap().request.id, request.id);
        assert!(presentation.acknowledge(request.id, now).is_some());
        assert!(presentation.acknowledge(request.id, now).is_none());
    }

    #[test]
    fn protected_presentation_ignores_an_old_answer_after_another_open_or_hide() {
        let mut presentation = WorkOverlayPresentation::default();
        let now = Instant::now();
        let target = TargetAppContext::default();
        let first = presentation.begin();
        presentation
            .prepare(
                first,
                OverlayOpenPayload::for_mode(OverlayMode::Stack),
                &target,
                now,
            )
            .unwrap();
        let second = presentation.begin();
        let shelf = OverlayOpenPayload::for_mode(OverlayMode::Shelf);
        assert!(presentation
            .prepare(first, shelf.clone(), &target, now)
            .is_none());
        presentation.prepare(second, shelf, &target, now).unwrap();
        assert!(presentation.acknowledge(first, now).is_none());
        assert_eq!(
            presentation.pending(now).unwrap().request.payload.mode,
            OverlayMode::Shelf
        );
        presentation.begin(); // Same cancellation as closing the window.
        assert!(presentation.acknowledge(second, now).is_none());
    }

    #[test]
    fn protected_presentation_expires_without_an_answer_and_the_next_open_still_works() {
        let mut presentation = WorkOverlayPresentation::default();
        let start = Instant::now();
        let target = TargetAppContext::default();
        let stack = OverlayOpenPayload::for_mode(OverlayMode::Stack);
        let first = presentation.begin();
        presentation
            .prepare(first, stack.clone(), &target, start)
            .unwrap();
        let expired = start + WORK_OVERLAY_OPEN_TIMEOUT;
        assert!(presentation.pending(expired).is_none());
        assert!(presentation.acknowledge(first, expired).is_none());
        let next = presentation.begin();
        presentation.prepare(next, stack, &target, expired).unwrap();
        assert!(presentation.acknowledge(next, expired).is_some());
    }

    #[test]
    fn overlay_topology_includes_both_quick_overlay_surfaces() {
        assert_eq!(
            ALL_WINDOW_LABELS,
            [
                "main",
                "quick-overlay",
                "quick-overlay-work",
                "ambient-hud",
                "shelf-popover"
            ]
        );
        assert_eq!(AMBIENT_HUD_AUTO_GC_TTL, Duration::from_secs(60));
        assert_eq!(SHELF_POPOVER_AUTO_GC_TTL, Duration::from_secs(15));
        assert_eq!(DRAG_STAGING_TTL, Duration::from_secs(15 * 60));
    }

    #[test]
    fn owner_ipc_overlay_action_parses_wayland_triggers_and_legacy_commands() {
        assert_eq!(
            OwnerIpcOverlayAction::parse("stack"),
            Some(OwnerIpcOverlayAction::OpenCopiedStack)
        );
        assert_eq!(
            OwnerIpcOverlayAction::parse("  Copied-Stack  "),
            Some(OwnerIpcOverlayAction::OpenCopiedStack)
        );
        assert_eq!(
            OwnerIpcOverlayAction::parse("overlay:stack"),
            Some(OwnerIpcOverlayAction::OpenCopiedStack)
        );
        assert_eq!(
            OwnerIpcOverlayAction::parse("shelf"),
            Some(OwnerIpcOverlayAction::OpenQuickShelf)
        );
        assert_eq!(
            OwnerIpcOverlayAction::parse("quick_shelf"),
            Some(OwnerIpcOverlayAction::OpenQuickShelf)
        );
        assert_eq!(
            OwnerIpcOverlayAction::parse("paste-next"),
            Some(OwnerIpcOverlayAction::PasteStackNext)
        );
        assert_eq!(
            OwnerIpcOverlayAction::parse("paste_next"),
            Some(OwnerIpcOverlayAction::PasteStackNext)
        );
        // Backwards-compatible v0.7.1 commands
        assert_eq!(
            OwnerIpcOverlayAction::parse("show"),
            Some(OwnerIpcOverlayAction::ShowMain)
        );
        assert_eq!(
            OwnerIpcOverlayAction::parse("toggle"),
            Some(OwnerIpcOverlayAction::ToggleMain)
        );
        assert_eq!(
            OwnerIpcOverlayAction::parse("send"),
            Some(OwnerIpcOverlayAction::OpenPage("send".into()))
        );
        assert_eq!(
            OwnerIpcOverlayAction::parse("circle"),
            Some(OwnerIpcOverlayAction::OpenPage("circle".into()))
        );
        assert_eq!(
            OwnerIpcOverlayAction::parse("settings"),
            Some(OwnerIpcOverlayAction::OpenPage("settings".into()))
        );
        // Rejects unknown/empty commands cleanly
        assert_eq!(OwnerIpcOverlayAction::parse(""), None);
        assert_eq!(OwnerIpcOverlayAction::parse("rm -rf"), None);
    }

    #[test]
    fn stage_items_for_drag_copies_sanitizes_and_prunes_by_ttl() {
        let dir = TempDir::new().expect("tempdir");
        let src_file = dir.path().join("source-report.pdf");
        fs::write(&src_file, b"%PDF-1.7 test").expect("write source file");

        // Create a non-drag 24h clipboard staging directory to verify drag GC never touches it.
        let clip_bundle = dir.path().join("staging").join("01900000-0000-7000-8000-000000000001");
        fs::create_dir_all(&clip_bundle).expect("create clip bundle");
        fs::write(clip_bundle.join("keep.txt"), b"keep").expect("write keep");

        let before_ms = now_unix_ms();
        let staged = stage_items_for_drag(
            dir.path(),
            &[
                DragStageItem::ExistingFile {
                    source_path: src_file.clone(),
                    display_name: Some("../evil/report.pdf".into()),
                    received: false,
                },
                DragStageItem::Text {
                    filename: "report.pdf".into(), // intentional collision with first item!
                    text: "hello drag".into(),
                },
                DragStageItem::Bytes {
                    filename: "shot.png".into(),
                    bytes: vec![0x89, b'P', b'N', b'G'],
                },
            ],
        )
        .expect("stage items");

        assert_eq!(staged.staged_paths.len(), 3);
        assert!(staged.expires_at_ms >= before_ms + (15 * 60 * 1000) - 5_000);
        assert!(staged.expires_at_ms <= before_ms + (15 * 60 * 1000) + 15_000);

        // Verify all paths are strictly inside `<data_dir>/staging/drag-*`, sanitized, and deduplicated.
        let staging_dir = dir.path().join("staging");
        for path_str in &staged.staged_paths {
            let p = PathBuf::from(path_str);
            assert!(p.exists(), "staged file should exist: {path_str}");
            assert!(p.starts_with(&staging_dir));
            assert!(!path_str.contains(".."));
        }
        assert_eq!(
            fs::read(&staged.staged_paths[0]).expect("read pdf"),
            b"%PDF-1.7 test"
        );
        fs::write(&staged.staged_paths[0], b"local drag edit").expect("edit exported file");
        assert_eq!(fs::read(&src_file).expect("read original"), b"%PDF-1.7 test");
        assert_eq!(
            fs::read_to_string(&staged.staged_paths[1]).expect("read txt"),
            "hello drag"
        );
        assert_eq!(
            fs::read(&staged.staged_paths[2]).expect("read png"),
            vec![0x89, b'P', b'N', b'G']
        );

        // Fresh batch survives 15m TTL check.
        assert_eq!(prune_expired_drag_staging(dir.path(), DRAG_STAGING_TTL), 0);
        assert!(Path::new(&staged.staged_paths[0]).exists());

        // Zero TTL sweeps the `drag-*` batch while preserving the non-drag 24h bundle!
        assert_eq!(prune_expired_drag_staging(dir.path(), Duration::ZERO), 1);
        assert!(!Path::new(&staged.staged_paths[0]).exists());
        assert!(clip_bundle.join("keep.txt").exists());
    }

    #[test]
    fn ambient_hud_state_respects_cd15_privacy_veil_and_round_trips_json() {
        let empty_stack = PasteStackState::new().to_state_dto(1_000);
        let mut hud = AmbientHudStateDto {
            active_otps: vec![serde_json::json!({ "id": "otp-1" })],
            paste_stack: empty_stack,
            pending_team_offers: vec![serde_json::json!({ "dispatch_id": "d-1" })],
            privacy_veil: false,
            work_safe: false,
            mask_otp_by_default: true,
        };
        assert!(hud.has_visible_content());
        assert!(hud.estimated_logical_height() >= 300.0);

        // CD-15: Privacy Veil suppresses OTP + Team Arrival Blade when Paste Stack is idle.
        hud.privacy_veil = true;
        assert!(!hud.has_visible_content());

        // The queue pill includes the next item's text and a Paste Next action.
        hud.paste_stack.armed = true;
        assert!(!hud.has_visible_content());
        hud.privacy_veil = false;
        assert!(hud.has_visible_content());

        let json = serde_json::to_string(&hud).expect("serialize AmbientHudStateDto");
        let decoded: AmbientHudStateDto =
            serde_json::from_str(&json).expect("deserialize AmbientHudStateDto");
        assert_eq!(decoded, hud);
    }

    #[test]
    fn ambient_hud_height_reserves_space_for_otp_and_other_satellites() {
        let mut hud = AmbientHudStateDto {
            active_otps: vec![serde_json::json!({ "id": "otp-1" })],
            paste_stack: PasteStackState::new().to_state_dto(1_000),
            pending_team_offers: vec![],
            privacy_veil: false,
            work_safe: false,
            mask_otp_by_default: true,
        };
        assert_eq!(hud.estimated_logical_height(), 176.0);
        // Multiple codes share the same card and add a pager, not another card.
        hud.active_otps.push(serde_json::json!({ "id": "otp-2" }));
        assert_eq!(hud.estimated_logical_height(), 176.0);
        hud.paste_stack.armed = true;
        assert_eq!(hud.estimated_logical_height(), 226.0);
        hud.pending_team_offers.push(serde_json::json!({ "dispatch_id": "d-1" }));
        assert_eq!(hud.estimated_logical_height(), 470.0);
        hud.privacy_veil = true;
        assert_eq!(hud.estimated_logical_height(), AMBIENT_HUD_MIN_HEIGHT_LOGICAL);
        hud.privacy_veil = false;
        hud.active_otps.clear();
        hud.pending_team_offers.clear();
        assert_eq!(hud.estimated_logical_height(), 180.0);
    }

    #[test]
    fn privacy_blocks_paste_next_without_consuming_the_queue() {
        let runtime = OverlayRuntimeState::new();
        let item_id = Uuid::from_u128(1);
        runtime.with_paste_stack(|stack| {
            stack.enqueue(
                PasteStackEntry {
                    item_id,
                    preview_label: "private".into(),
                    is_otp: false,
                    expires_at_ms: None,
                    is_concealed: false,
                },
                now_unix_ms(),
            );
        });
        runtime.set_content_hidden(true);
        assert!(load_records_into_paste_stack(&runtime, PasteStackMode::Lifo, []).is_err());
        assert_eq!(runtime.paste_stack_state_dto().mode, PasteStackMode::Fifo);
        assert!(pop_next_from_paste_stack(&runtime).is_err());
        assert_eq!(runtime.paste_stack_state_dto().items.len(), 1);
        runtime.set_content_hidden(false);
        assert_eq!(pop_next_from_paste_stack(&runtime).unwrap().0, Some(item_id));
    }

    #[test]
    fn overlay_payload_and_shelf_popover_mode_match_frontend_json() {
        let open = OverlayOpenPayload {
            mode: OverlayMode::Stack,
            target_app_name: Some("VS Code".into()),
            target_app_id: Some("Code.exe".into()),
            target_is_elevated: Some(false),
            can_auto_paste: Some(true),
            needs_paste_permission: None,
            initial_query: Some("token".into()),
            initial_device_id: None,
            initial_space: Some("work".into()),
            peek_side: Some(PeekSide::Right),
            spaces: None,
            privacy_veil: Some(false),
        };
        let json = serde_json::to_string(&open).expect("serialize OverlayOpenPayload");
        assert!(json.contains("\"mode\":\"stack\""));
        assert!(json.contains("\"peek_side\":\"right\""));
        let decoded: OverlayOpenPayload =
            serde_json::from_str(&json).expect("deserialize OverlayOpenPayload");
        assert_eq!(decoded, open);

        let devices = ShelfPopoverMode::Devices {
            active_device_id: Some("dev-1".into()),
            space_scope: Some("both".into()),
        };
        let dev_json = serde_json::to_string(&devices).expect("serialize devices popover");
        assert!(dev_json.contains("\"kind\":\"devices\""));

        let ql = ShelfPopoverMode::QuickLook {
            item_id: "item-1".into(),
            item: None,
        };
        let ql_json = serde_json::to_string(&ql).expect("serialize quick-look popover");
        assert!(ql_json.contains("\"kind\":\"quick-look\""));
    }

    #[test]
    fn transparent_window_init_script_covers_all_overlay_routes_before_css_paints() {
        // Every non-main overlay window label in ALL_WINDOW_LABELS plus legacy otp-pill must be covered.
        for label in ALL_WINDOW_LABELS
            .iter()
            .copied()
            .filter(|label| *label != MAIN_WINDOW_LABEL)
        {
            assert!(
                TRANSPARENT_OVERLAY_WINDOW_ROUTES.contains(&label),
                "missing transparent overlay route for label {label}"
            );
        }
        assert!(TRANSPARENT_OVERLAY_WINDOW_ROUTES.contains(&"otp-pill"));

        for route in TRANSPARENT_OVERLAY_WINDOW_ROUTES {
            let script = transparent_window_init_script(route);
            assert!(script.starts_with("(function(){"));
            assert!(script.ends_with("})();"));
            assert!(
                script.contains(&format!("var route=\"{route}\";")),
                "script for {route} must embed JSON-escaped route"
            );
            assert!(
                script.contains("root.dataset.window=route;"),
                "script for {route} must set documentElement.dataset.window"
            );
            assert!(
                script.contains("root.dataset.surface=\"transparent\";"),
                "script for {route} must set documentElement.dataset.surface=\"transparent\""
            );
            assert!(
                script.contains("if(!apply())"),
                "script for {route} must apply synchronously at document start"
            );
            assert!(
                script.contains("DOMContentLoaded"),
                "script for {route} must keep a fallback when documentElement is not yet attached"
            );
        }

        // Verify special characters are safely JSON-escaped instead of breaking JS syntax.
        let escaped = transparent_window_init_script("custom\"route\\test");
        assert!(escaped.contains("var route=\"custom\\\"route\\\\test\";"));
    }

    #[tokio::test]
    async fn guarded_auto_gc_cancels_on_reshow_and_fires_when_idle() {
        let gen = Arc::new(AtomicU64::new(0));
        let fired = Arc::new(AtomicBool::new(false));

        // Schedule GC, then cancel (simulating re-showing ambient-hud or shelf-popover).
        let fired_c = Arc::clone(&fired);
        let (_, handle) = spawn_guarded_auto_gc(
            Arc::clone(&gen),
            Duration::from_millis(30),
            move || {
                fired_c.store(true, Ordering::SeqCst);
            },
        );
        cancel_auto_gc_generation(&gen);
        let ran = handle.await.expect("join cancelled gc");
        assert!(!ran);
        assert!(!fired.load(Ordering::SeqCst));

        // Schedule GC and let it expire untouched -> callback executes cleanly.
        let fired_c2 = Arc::clone(&fired);
        let (_, handle2) = spawn_guarded_auto_gc(
            Arc::clone(&gen),
            Duration::from_millis(20),
            move || {
                fired_c2.store(true, Ordering::SeqCst);
            },
        );
        let ran2 = handle2.await.expect("join expired gc");
        assert!(ran2);
        assert!(fired.load(Ordering::SeqCst));
    }
}
