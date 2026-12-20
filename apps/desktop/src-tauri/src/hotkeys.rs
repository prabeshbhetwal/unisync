//! Multi-action global hotkey preferences, validation (`CD-01`–`CD-05`), v0.7.1 legacy migration,
//! and Tauri v2 global-shortcut registration for UniSync Aether v5.1.
//!
//! Actions supported:
//! - [`HotkeyAction::CopiedStack`] — Cursor/caret-anchored Quick Copied Stack (`Alt+Shift+V`)
//! - [`HotkeyAction::QuickShelf`] — Bottom-docked visual Quick Shelf
//!   (`Command+Shift+V` macOS · `Ctrl+Shift+V` Windows · `Super+Shift+V` Linux)
//! - [`HotkeyAction::PasteNext`] — Zero-focus sequential FIFO/LIFO Paste Next
//!   (`Control+Shift+V` macOS · `Ctrl+Alt+Shift+V` Windows/Linux)
//! - [`HotkeyAction::MainWindow`] — Optional Main Split Studio shortcut (`None` by default)
//!
//! Safety invariants (`CD-01`–`CD-05`):
//! - Permanently rejects OS quit shortcuts (`⌘Q`, `Cmd+Q`, `Command+Q`, `Super+Q`, `Meta+Q`,
//!   `Ctrl+Q`, `Control+Q`, `CommandOrControl+Q`) and `Alt+F4`.
//! - Rejects modifier-less bare keys globally (`CD-03`) and duplicate bindings across actions.
//! - Migrates v0.7.1 `DesktopPrefs.hotkey` without clobbering existing v5.1 preferences.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
use tracing::warn;

/// Compile-time or test-injected target operating system for platform hotkey defaults & resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TargetPlatform {
    MacOs,
    Windows,
    Linux,
}

impl TargetPlatform {
    /// Returns the operating system this binary is compiled for.
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

/// Curated global hotkey presets matching `HotkeyPresetId` in `apps/desktop/src/types.ts` (`CD-02`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HotkeyPresetId {
    #[default]
    Standard,
    PlainTextPurist,
    StackOnly,
}

impl HotkeyPresetId {
    /// All supported curated hotkey presets in canonical advertisement order.
    pub const ALL: &'static [Self] = &[Self::Standard, Self::PlainTextPurist, Self::StackOnly];

    /// Canonical snake_case preset ID matching serde wire representation and remote-control snapshots.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::PlainTextPurist => "plain_text_purist",
            Self::StackOnly => "stack_only",
        }
    }

    /// Strictly parses a canonical snake_case preset ID (rejecting unknown names, whitespace, and control chars).
    pub fn parse_id(raw: &str) -> Option<Self> {
        match raw {
            "standard" => Some(Self::Standard),
            "plain_text_purist" => Some(Self::PlainTextPurist),
            "stack_only" => Some(Self::StackOnly),
            _ => None,
        }
    }

    /// Returns the bounded, unique, UTF-8 preset IDs advertised to remote controllers.
    pub fn available_ids() -> Vec<String> {
        Self::ALL.iter().map(|id| id.as_str().to_string()).collect()
    }
}

/// Distinct global shortcut actions managed by UniSync Aether v5.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HotkeyAction {
    CopiedStack,
    QuickShelf,
    PasteNext,
    MainWindow,
}

impl HotkeyAction {
    /// Human-readable label used in validation errors and registration diagnostics.
    pub const fn label(self) -> &'static str {
        match self {
            Self::CopiedStack => "Quick Copied Stack",
            Self::QuickShelf => "Quick Shelf",
            Self::PasteNext => "Paste Next",
            Self::MainWindow => "Main Split Studio",
        }
    }
}

/// Multi-action global hotkey & overlay input preferences matching `HotkeyPrefsDto` in
/// `apps/desktop/src/types.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyPrefs {
    pub preset: HotkeyPresetId,
    pub copied_stack: String,
    pub quick_shelf: String,
    pub paste_next: String,
    pub main_window: Option<String>,
    pub bare_digits_fast_paste: bool,
    pub experimental_auto_pop: bool,
}

/// Type alias matching the frontend DTO name in `apps/desktop/src/types.ts`.
#[allow(dead_code)]
pub type HotkeyPrefsDto = HotkeyPrefs;

impl Default for HotkeyPrefs {
    fn default() -> Self {
        Self::default_for_platform(TargetPlatform::current())
    }
}

impl HotkeyPrefs {
    /// Returns the canonical `CD-01`–`CD-05` standard defaults for `platform`:
    /// - macOS: `Alt+Shift+V` (Stack), `Command+Shift+V` (Shelf), `Control+Shift+V` (Paste Next)
    /// - Linux: `Alt+Shift+V` (Stack), `Super+Shift+V` (Shelf), `Ctrl+Alt+Shift+V` (Paste Next)
    /// - Windows: `Alt+Shift+V` (Stack), `Ctrl+Shift+V` (Shelf), `Ctrl+Alt+Shift+V` (Paste Next)
    pub fn default_for_platform(platform: TargetPlatform) -> Self {
        Self::for_preset(HotkeyPresetId::Standard, platform)
    }

    /// Returns the canonical shortcut set for a given [`HotkeyPresetId`] and [`TargetPlatform`].
    pub fn for_preset(preset: HotkeyPresetId, platform: TargetPlatform) -> Self {
        let paste_next = match platform {
            TargetPlatform::MacOs => "Control+Shift+V",
            TargetPlatform::Windows | TargetPlatform::Linux => "Ctrl+Alt+Shift+V",
        };
        let (copied_stack, quick_shelf) = match preset {
            HotkeyPresetId::Standard => (
                "Alt+Shift+V",
                match platform {
                    TargetPlatform::MacOs => "Command+Shift+V",
                    TargetPlatform::Linux => "Super+Shift+V",
                    TargetPlatform::Windows => "Ctrl+Shift+V",
                },
            ),
            HotkeyPresetId::PlainTextPurist => ("Alt+Shift+V", "Alt+Shift+S"),
            HotkeyPresetId::StackOnly => ("Alt+Shift+V", ""),
        };

        Self {
            preset,
            copied_stack: copied_stack.to_string(),
            quick_shelf: quick_shelf.to_string(),
            paste_next: paste_next.to_string(),
            main_window: None,
            bare_digits_fast_paste: false,
            experimental_auto_pop: false,
        }
    }

    /// Returns all currently bound (non-empty) `(HotkeyAction, shortcut)` pairs in deterministic order.
    pub fn bindings(&self) -> Vec<(HotkeyAction, &str)> {
        fn push_if_non_empty<'a>(
            out: &mut Vec<(HotkeyAction, &'a str)>,
            action: HotkeyAction,
            raw: &'a str,
        ) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                out.push((action, trimmed));
            }
        }
        let mut out = Vec::with_capacity(4);
        push_if_non_empty(&mut out, HotkeyAction::CopiedStack, &self.copied_stack);
        push_if_non_empty(&mut out, HotkeyAction::QuickShelf, &self.quick_shelf);
        push_if_non_empty(&mut out, HotkeyAction::PasteNext, &self.paste_next);
        if let Some(ref main_win) = self.main_window {
            push_if_non_empty(&mut out, HotkeyAction::MainWindow, main_win);
        }
        out
    }

    /// Returns the primary shortcut string to mirror into legacy `DesktopPrefs.hotkey` /
    /// `StatusDto.hotkey` for backwards compatibility with older clients.
    pub fn legacy_hotkey(&self) -> String {
        for candidate in [
            self.quick_shelf.trim(),
            self.copied_stack.trim(),
            self.paste_next.trim(),
        ] {
            if !candidate.is_empty() {
                return candidate.to_string();
            }
        }
        Self::default().quick_shelf
    }
}

/// Platform-resolved, modifier-order-independent representation of a validated global shortcut.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NormalizedChord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub super_key: bool,
    /// Canonical key token accepted by `global_hotkey::hotkey::HotKey::from_str` (e.g. `"V"`, `"F8"`).
    pub key: String,
}

impl NormalizedChord {
    /// Returns `true` when at least one modifier key is held.
    pub fn has_modifier(&self) -> bool {
        self.ctrl || self.alt || self.shift || self.super_key
    }

    /// Formats the chord into a canonical string accepted unconditionally by
    /// `tauri_plugin_global_shortcut::Shortcut::from_str`.
    pub fn to_tauri_shortcut_str(&self) -> String {
        let mut parts: Vec<&str> = Vec::with_capacity(5);
        if self.ctrl {
            parts.push("Control");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.super_key {
            parts.push("Super");
        }
        parts.push(&self.key);
        parts.join("+")
    }
}

/// Expands compact macOS symbol chords such as `⌘Q`, `⌘⇧V`, `⌥⇧V`, `⌃⇧V` into `+`-delimited tokens.
fn expand_symbol_tokens(raw: &str) -> Vec<String> {
    let mut expanded = String::with_capacity(raw.len() + 16);
    for ch in raw.chars() {
        match ch {
            '⌘' => expanded.push_str("+Command+"),
            '⌥' => expanded.push_str("+Alt+"),
            '⌃' => expanded.push_str("+Control+"),
            '⇧' => expanded.push_str("+Shift+"),
            other => expanded.push(other),
        }
    }
    let has_symbol = raw.chars().any(|c| matches!(c, '⌘' | '⌥' | '⌃' | '⇧'));
    if has_symbol {
        expanded
            .split('+')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    } else {
        raw.split('+').map(|s| s.trim().to_string()).collect()
    }
}

fn canonicalize_key_token(token: &str) -> Result<String, String> {
    let upper = token.trim().to_ascii_uppercase();
    if upper.is_empty() {
        return Err("empty key token".into());
    }
    // Single ASCII letter or digit
    if upper.len() == 1 {
        let b = upper.as_bytes()[0];
        if b.is_ascii_uppercase() || b.is_ascii_digit() {
            return Ok(upper);
        }
        let named = match b {
            b'`' => Some("Backquote"),
            b'-' => Some("Minus"),
            b'=' => Some("Equal"),
            b'[' => Some("BracketLeft"),
            b']' => Some("BracketRight"),
            b'\\' => Some("Backslash"),
            b';' => Some("Semicolon"),
            b'\'' => Some("Quote"),
            b',' => Some("Comma"),
            b'.' => Some("Period"),
            b'/' => Some("Slash"),
            _ => None,
        };
        if let Some(name) = named {
            return Ok(name.to_string());
        }
        return Err(format!("unsupported key '{token}'"));
    }

    if let Some(letter) = upper.strip_prefix("KEY") {
        if letter.len() == 1 && letter.as_bytes()[0].is_ascii_uppercase() {
            return Ok(letter.to_string());
        }
    }
    if let Some(digit) = upper.strip_prefix("DIGIT") {
        if digit.len() == 1 && digit.as_bytes()[0].is_ascii_digit() {
            return Ok(digit.to_string());
        }
    }
    if let Some(fnum) = upper.strip_prefix('F') {
        if let Ok(n) = fnum.parse::<u8>() {
            if (1..=24).contains(&n) {
                return Ok(format!("F{n}"));
            }
        }
    }

    let canonical = match upper.as_str() {
        "SPACE" => "Space",
        "TAB" => "Tab",
        "ENTER" | "RETURN" => "Enter",
        "BACKSPACE" => "Backspace",
        "DELETE" | "DEL" => "Delete",
        "INSERT" | "INS" => "Insert",
        "HOME" => "Home",
        "END" => "End",
        "PAGEUP" | "PGUP" => "PageUp",
        "PAGEDOWN" | "PGDN" => "PageDown",
        "UP" | "ARROWUP" => "ArrowUp",
        "DOWN" | "ARROWDOWN" => "ArrowDown",
        "LEFT" | "ARROWLEFT" => "ArrowLeft",
        "RIGHT" | "ARROWRIGHT" => "ArrowRight",
        "BACKQUOTE" | "GRAVE" => "Backquote",
        "MINUS" => "Minus",
        "EQUAL" => "Equal",
        "BRACKETLEFT" => "BracketLeft",
        "BRACKETRIGHT" => "BracketRight",
        "BACKSLASH" => "Backslash",
        "SEMICOLON" => "Semicolon",
        "QUOTE" => "Quote",
        "COMMA" => "Comma",
        "PERIOD" => "Period",
        "SLASH" => "Slash",
        "PAUSE" | "PAUSEBREAK" => "Pause",
        _ => return Err(format!("unsupported key '{token}'")),
    };
    Ok(canonical.to_string())
}

/// Parses and normalizes a shortcut string into a platform-resolved [`NormalizedChord`].
pub fn parse_and_normalize_chord(
    raw: &str,
    platform: TargetPlatform,
) -> Result<NormalizedChord, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("shortcut cannot be empty".into());
    }
    let tokens = expand_symbol_tokens(trimmed);
    if tokens.is_empty() || tokens.iter().any(|t| t.is_empty()) {
        return Err(format!("malformed shortcut '{trimmed}'"));
    }

    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut super_key = false;
    let mut main_key: Option<String> = None;

    for token in tokens {
        if main_key.is_some() {
            return Err(format!(
                "invalid shortcut '{trimmed}': modifiers must come before a single key"
            ));
        }
        match token.to_ascii_uppercase().as_str() {
            "CTRL" | "CONTROL" => ctrl = true,
            "ALT" | "OPTION" | "OPT" => alt = true,
            "SHIFT" => shift = true,
            "CMD" | "COMMAND" | "SUPER" | "META" | "WIN" | "WINDOWS" => super_key = true,
            "COMMANDORCONTROL" | "COMMANDORCTRL" | "CMDORCTRL" | "CMDORCONTROL" => match platform {
                TargetPlatform::MacOs => super_key = true,
                TargetPlatform::Windows | TargetPlatform::Linux => ctrl = true,
            },
            _ => {
                main_key = Some(canonicalize_key_token(&token).map_err(|reason| {
                    format!("invalid shortcut '{trimmed}': {reason}")
                })?);
            }
        }
    }

    let Some(key) = main_key else {
        return Err(format!(
            "invalid shortcut '{trimmed}': must include a non-modifier key"
        ));
    };

    let chord = NormalizedChord {
        ctrl,
        alt,
        shift,
        super_key,
        key,
    };
    if !chord.has_modifier() {
        return Err(format!(
            "invalid shortcut '{trimmed}': global shortcuts must include at least one modifier key (CD-03)"
        ));
    }

    // Verify compatibility with `tauri-plugin-global-shortcut` (`global_hotkey::hotkey::HotKey`).
    let tauri_str = chord.to_tauri_shortcut_str();
    Shortcut::from_str(&tauri_str)
        .map_err(|e| format!("shortcut '{trimmed}' is not supported by OS hotkey backend: {e}"))?;

    Ok(chord)
}

/// Returns `true` if `chord` is a permanently banned OS quit shortcut (`CD-04`):
/// `⌘Q`, `Cmd+Q`, `Command+Q`, `Super+Q`, `Meta+Q`, `Ctrl+Q`, `Control+Q`, `CommandOrControl+Q`.
pub fn is_reserved_quit_chord(chord: &NormalizedChord) -> bool {
    chord.key == "Q" && !chord.shift && !chord.alt && (chord.super_key || chord.ctrl)
}

/// Returns `true` if `chord` is `Alt+F4` (OS close window shortcut).
fn is_reserved_close_chord(chord: &NormalizedChord) -> bool {
    chord.key == "F4" && chord.alt && !chord.ctrl && !chord.shift && !chord.super_key
}

/// Validates a single non-empty hotkey string against `CD-01`–`CD-05` rules.
pub fn validate_single_hotkey(
    raw: &str,
    platform: TargetPlatform,
) -> Result<NormalizedChord, String> {
    let chord = parse_and_normalize_chord(raw, platform)?;
    if is_reserved_quit_chord(&chord) {
        return Err(format!(
            "Shortcut '{}' is permanently reserved for quitting applications (CD-04: Cmd+Q / Super+Q / Ctrl+Q cannot be bound)",
            raw.trim()
        ));
    }
    if is_reserved_close_chord(&chord) {
        return Err(format!(
            "Shortcut '{}' is reserved by the OS to close windows and cannot be bound",
            raw.trim()
        ));
    }
    Ok(chord)
}

/// Validates every configured shortcut in [`HotkeyPrefs`] for the current operating system.
pub fn validate_hotkey_prefs(prefs: &HotkeyPrefs) -> Result<(), String> {
    validate_hotkey_prefs_for_platform(prefs, TargetPlatform::current())
}

/// Validates every configured shortcut in [`HotkeyPrefs`] for an explicit [`TargetPlatform`]:
/// - Each non-empty chord must parse and carry at least one modifier.
/// - Permanently rejects `Cmd+Q` / `Command+Q` / `Super+Q` / `⌘Q` / `Ctrl+Q` (`CD-04`) and `Alt+F4`.
/// - Rejects duplicate chords across `copied_stack`, `quick_shelf`, `paste_next`, and `main_window`.
pub fn validate_hotkey_prefs_for_platform(
    prefs: &HotkeyPrefs,
    platform: TargetPlatform,
) -> Result<(), String> {
    let mut seen: HashMap<NormalizedChord, HotkeyAction> = HashMap::with_capacity(4);
    for (action, raw) in prefs.bindings() {
        let chord = validate_single_hotkey(raw, platform)
            .map_err(|err| format!("{}: {err}", action.label()))?;
        if let Some(prev_action) = seen.insert(chord, action) {
            return Err(format!(
                "Duplicate shortcut '{}': already assigned to both {} and {}",
                raw,
                prev_action.label(),
                action.label()
            ));
        }
    }
    Ok(())
}

fn is_legacy_default_hotkey(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "" | "commandorcontrol+shift+v" | "cmdorctrl+shift+v" | "ctrl+shift+v" | "control+shift+v"
    )
}

/// Non-breaking migration from v0.7.1 `DesktopPrefs.hotkey` into v5.1 [`HotkeyPrefs`].
///
/// - If `existing` is `Some(prefs)`, preserves the user's v5.1 preferences untouched.
/// - If `existing` is `None`:
///   - Stock v0.7.1 defaults (`"Ctrl+Shift+V"` / `"CommandOrControl+Shift+V"`) upgrade cleanly
///     to the `CD-02` platform defaults (notably `"Super+Shift+V"` on Linux to avoid terminal paste
///     collisions, and `"Command+Shift+V"` on macOS).
///   - A valid custom v0.7.1 shortcut is preserved as `quick_shelf` (resolving any collision with
///     default `copied_stack` or `paste_next` so the migrated preferences always pass validation).
///   - Any invalid or banned (`CD-04` quit) legacy value falls back safely to platform defaults.
pub fn migrate_from_legacy_hotkey(legacy: &str, existing: Option<HotkeyPrefs>) -> HotkeyPrefs {
    migrate_from_legacy_hotkey_for_platform(legacy, existing, TargetPlatform::current())
}

/// Platform-parameterized variant of [`migrate_from_legacy_hotkey`] for cross-OS unit testing.
pub fn migrate_from_legacy_hotkey_for_platform(
    legacy: &str,
    existing: Option<HotkeyPrefs>,
    platform: TargetPlatform,
) -> HotkeyPrefs {
    if let Some(prefs) = existing {
        return prefs;
    }

    let mut migrated = HotkeyPrefs::default_for_platform(platform);
    let trimmed = legacy.trim();
    if is_legacy_default_hotkey(trimmed) {
        return migrated;
    }

    let Ok(custom_chord) = validate_single_hotkey(trimmed, platform) else {
        return migrated;
    };

    migrated.quick_shelf = trimmed.to_string();

    // Resolve any collision between the user's migrated custom shortcut and the new v5.1 defaults.
    if let Ok(stack_chord) = parse_and_normalize_chord(&migrated.copied_stack, platform) {
        if stack_chord == custom_chord {
            migrated.copied_stack = "Alt+Shift+C".to_string();
        }
    }
    if let Ok(next_chord) = parse_and_normalize_chord(&migrated.paste_next, platform) {
        if next_chord == custom_chord {
            migrated.paste_next = match platform {
                TargetPlatform::MacOs => "Control+Alt+Shift+V".to_string(),
                TargetPlatform::Windows | TargetPlatform::Linux => "Ctrl+Alt+Shift+N".to_string(),
            };
        }
    }

    if validate_hotkey_prefs_for_platform(&migrated, platform).is_err() {
        return HotkeyPrefs::default_for_platform(platform);
    }
    migrated
}

/// Summary returned by [`register_hotkey_prefs`] describing which global actions bound cleanly.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeyRegistrationReport {
    pub registered: Vec<HotkeyAction>,
    pub failed: Vec<(HotkeyAction, String)>,
}

impl HotkeyRegistrationReport {
    /// Returns `true` if at least one global hotkey was successfully registered with the OS.
    pub fn any_registered(&self) -> bool {
        !self.registered.is_empty()
    }

    /// Returns `true` if every configured non-empty binding registered with zero errors.
    #[allow(dead_code)]
    pub fn all_registered(&self) -> bool {
        self.failed.is_empty()
    }
}

/// Validates and registers all active shortcuts in `prefs` with `tauri-plugin-global-shortcut`,
/// invoking `callback(app, action)` on [`ShortcutState::Pressed`].
///
/// Validation runs **before** unregistering existing shortcuts so invalid updates (e.g. `Cmd+Q`
/// or duplicate chords) never leave the application without working hotkeys.
pub fn register_hotkey_prefs<F>(
    app: &AppHandle,
    prefs: &HotkeyPrefs,
    callback: F,
) -> Result<HotkeyRegistrationReport, String>
where
    F: Fn(&AppHandle, HotkeyAction) + Send + Sync + 'static,
{
    register_hotkey_prefs_inner(app, prefs, None, callback)
}

/// Shutdown-aware variant of [`register_hotkey_prefs`] that checks `shutting_down` before
/// dispatching any blocking main-thread global-shortcut call.
pub fn register_hotkey_prefs_with_shutdown<F>(
    app: &AppHandle,
    prefs: &HotkeyPrefs,
    shutting_down: &AtomicBool,
    callback: F,
) -> Result<HotkeyRegistrationReport, String>
where
    F: Fn(&AppHandle, HotkeyAction) + Send + Sync + 'static,
{
    register_hotkey_prefs_inner(app, prefs, Some(shutting_down), callback)
}

fn register_hotkey_prefs_inner<F>(
    app: &AppHandle,
    prefs: &HotkeyPrefs,
    shutting_down: Option<&AtomicBool>,
    callback: F,
) -> Result<HotkeyRegistrationReport, String>
where
    F: Fn(&AppHandle, HotkeyAction) + Send + Sync + 'static,
{
    let is_shutting_down = || shutting_down.is_some_and(|flag| flag.load(Ordering::Acquire));
    if is_shutting_down() {
        return Err("Desktop host is shutting down.".into());
    }

    let platform = TargetPlatform::current();
    validate_hotkey_prefs_for_platform(prefs, platform)?;

    let mut prepared: Vec<(HotkeyAction, String, Shortcut)> = Vec::with_capacity(4);
    for (action, raw) in prefs.bindings() {
        let chord = parse_and_normalize_chord(raw, platform)?;
        let shortcut = Shortcut::from_str(&chord.to_tauri_shortcut_str())
            .map_err(|e| format!("{}: failed parsing shortcut '{raw}': {e}", action.label()))?;
        prepared.push((action, raw.to_string(), shortcut));
    }

    if is_shutting_down() {
        return Err("Desktop host is shutting down.".into());
    }
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();

    let cb = Arc::new(callback);
    let mut report = HotkeyRegistrationReport::default();

    for (action, raw, shortcut) in prepared {
        if is_shutting_down() {
            return Err("Desktop host is shutting down.".into());
        }
        let handler_cb = Arc::clone(&cb);
        match gs.on_shortcut(shortcut, move |app_handle, _sc, event| {
            if event.state == ShortcutState::Pressed {
                handler_cb(app_handle, action);
            }
        }) {
            Ok(()) => report.registered.push(action),
            Err(err) => {
                let msg = format!("failed registering {} ('{raw}'): {err}", action.label());
                warn!("{msg}");
                report.failed.push((action, msg));
            }
        }
    }

    Ok(report)
}

/// Unregisters all global shortcuts currently held by UniSync.
pub fn unregister_all_hotkeys(app: &AppHandle) {
    let _ = app.global_shortcut().unregister_all();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_defaults_match_cd01_cd05_and_frontend_api() {
        let linux = HotkeyPrefs::default_for_platform(TargetPlatform::Linux);
        assert_eq!(linux.preset, HotkeyPresetId::Standard);
        assert_eq!(linux.copied_stack, "Alt+Shift+V");
        assert_eq!(linux.quick_shelf, "Super+Shift+V");
        assert_eq!(linux.paste_next, "Ctrl+Alt+Shift+V");
        assert_eq!(linux.main_window, None);
        assert!(!linux.bare_digits_fast_paste);
        assert!(!linux.experimental_auto_pop);
        assert!(validate_hotkey_prefs_for_platform(&linux, TargetPlatform::Linux).is_ok());

        let mac = HotkeyPrefs::default_for_platform(TargetPlatform::MacOs);
        assert_eq!(mac.copied_stack, "Alt+Shift+V");
        assert_eq!(mac.quick_shelf, "Command+Shift+V");
        assert_eq!(mac.paste_next, "Control+Shift+V");
        assert_eq!(mac.main_window, None);
        assert!(validate_hotkey_prefs_for_platform(&mac, TargetPlatform::MacOs).is_ok());

        let win = HotkeyPrefs::default_for_platform(TargetPlatform::Windows);
        assert_eq!(win.copied_stack, "Alt+Shift+V");
        assert_eq!(win.quick_shelf, "Ctrl+Shift+V");
        assert_eq!(win.paste_next, "Ctrl+Alt+Shift+V");
        assert_eq!(win.main_window, None);
        assert!(validate_hotkey_prefs_for_platform(&win, TargetPlatform::Windows).is_ok());
    }

    #[test]
    fn all_presets_validate_cleanly_including_stack_only_unbound_shelf() {
        for platform in [
            TargetPlatform::MacOs,
            TargetPlatform::Windows,
            TargetPlatform::Linux,
        ] {
            for preset in [
                HotkeyPresetId::Standard,
                HotkeyPresetId::PlainTextPurist,
                HotkeyPresetId::StackOnly,
            ] {
                let prefs = HotkeyPrefs::for_preset(preset, platform);
                assert!(
                    validate_hotkey_prefs_for_platform(&prefs, platform).is_ok(),
                    "preset {preset:?} on {platform:?} should be valid"
                );
            }
        }

        let stack_only = HotkeyPrefs::for_preset(HotkeyPresetId::StackOnly, TargetPlatform::Linux);
        assert_eq!(stack_only.quick_shelf, "");
        assert_eq!(stack_only.bindings().len(), 2);
        assert_eq!(stack_only.legacy_hotkey(), "Alt+Shift+V");
    }

    #[test]
    fn cd04_permanently_rejects_quit_chords_everywhere() {
        let banned_chords = [
            "Cmd+Q",
            "Command+Q",
            "Super+Q",
            "Meta+Q",
            "⌘Q",
            "⌘+Q",
            "Ctrl+Q",
            "Control+Q",
            "CommandOrControl+Q",
            "cmd+q",
            "super + q",
            "⌃Q",
        ];

        for platform in [
            TargetPlatform::MacOs,
            TargetPlatform::Windows,
            TargetPlatform::Linux,
        ] {
            for banned in banned_chords {
                let err = validate_single_hotkey(banned, platform)
                    .expect_err(&format!("{banned} must be rejected on {platform:?}"));
                assert!(
                    err.contains("CD-04") || err.to_ascii_lowercase().contains("quit"),
                    "error for {banned} should be descriptive: {err}"
                );

                // Also verify validate_hotkey_prefs rejects it in every slot.
                let mut prefs = HotkeyPrefs::default_for_platform(platform);
                prefs.main_window = Some(banned.to_string());
                assert!(validate_hotkey_prefs_for_platform(&prefs, platform).is_err());

                let mut prefs_stack = HotkeyPrefs::default_for_platform(platform);
                prefs_stack.copied_stack = banned.to_string();
                assert!(validate_hotkey_prefs_for_platform(&prefs_stack, platform).is_err());
            }
        }

        // Alt+F4 is also rejected; however Shift-qualified chords like Command+Shift+Q are allowed.
        assert!(validate_single_hotkey("Alt+F4", TargetPlatform::Windows).is_err());
        assert!(validate_single_hotkey("Command+Shift+Q", TargetPlatform::MacOs).is_ok());
    }

    #[test]
    fn rejects_modifierless_bare_keys_malformed_chords_and_duplicates() {
        assert!(validate_single_hotkey("V", TargetPlatform::Windows).is_err());
        assert!(validate_single_hotkey("1", TargetPlatform::MacOs).is_err());
        assert!(validate_single_hotkey("Ctrl++V", TargetPlatform::Windows).is_err());
        assert!(validate_single_hotkey("Ctrl+Shift", TargetPlatform::Windows).is_err());
        assert!(validate_single_hotkey("Ctrl+V+Shift", TargetPlatform::Windows).is_err());

        // Exact and alias/order-permuted duplicate detection
        let mut dup = HotkeyPrefs::default_for_platform(TargetPlatform::Windows);
        dup.copied_stack = "Shift+Ctrl+v".to_string(); // same as default quick_shelf Ctrl+Shift+V
        let err = validate_hotkey_prefs_for_platform(&dup, TargetPlatform::Windows)
            .expect_err("duplicate shortcut must fail");
        assert!(err.contains("Duplicate"));
        assert!(err.contains("Quick Copied Stack"));
        assert!(err.contains("Quick Shelf"));

        // Synonym duplicates on macOS: Cmd+Shift+V == Command+Shift+V == Super+Shift+V == CommandOrControl+Shift+V
        let mut mac_dup = HotkeyPrefs::default_for_platform(TargetPlatform::MacOs);
        mac_dup.main_window = Some("CommandOrControl+Shift+V".to_string());
        assert!(validate_hotkey_prefs_for_platform(&mac_dup, TargetPlatform::MacOs).is_err());

        let mut linux_dup = HotkeyPrefs::default_for_platform(TargetPlatform::Linux);
        linux_dup.main_window = Some("Meta+Shift+V".to_string());
        assert!(validate_hotkey_prefs_for_platform(&linux_dup, TargetPlatform::Linux).is_err());
    }

    #[test]
    fn migrates_legacy_v071_hotkey_without_breaking_existing_v5_prefs() {
        // 1. Existing v5.1 prefs are preserved verbatim.
        let custom_existing = HotkeyPrefs {
            preset: HotkeyPresetId::PlainTextPurist,
            copied_stack: "Alt+Shift+V".into(),
            quick_shelf: "Alt+Shift+S".into(),
            paste_next: "Ctrl+Alt+Shift+V".into(),
            main_window: Some("Ctrl+Alt+Shift+U".into()),
            bare_digits_fast_paste: true,
            experimental_auto_pop: false,
        };
        let kept = migrate_from_legacy_hotkey_for_platform(
            "Ctrl+Shift+K",
            Some(custom_existing.clone()),
            TargetPlatform::Windows,
        );
        assert_eq!(kept, custom_existing);

        // 2. Legacy v0.7.1 default on Linux upgrades cleanly to Super+Shift+V (CD-02).
        let linux_mig =
            migrate_from_legacy_hotkey_for_platform("Ctrl+Shift+V", None, TargetPlatform::Linux);
        assert_eq!(linux_mig.quick_shelf, "Super+Shift+V");
        assert_eq!(linux_mig.copied_stack, "Alt+Shift+V");
        assert_eq!(linux_mig.paste_next, "Ctrl+Alt+Shift+V");
        assert!(validate_hotkey_prefs_for_platform(&linux_mig, TargetPlatform::Linux).is_ok());

        // 3. Legacy v0.7.1 default on macOS upgrades cleanly to Command+Shift+V.
        let mac_mig = migrate_from_legacy_hotkey_for_platform(
            "CommandOrControl+Shift+V",
            None,
            TargetPlatform::MacOs,
        );
        assert_eq!(mac_mig.quick_shelf, "Command+Shift+V");
        assert_eq!(mac_mig.paste_next, "Control+Shift+V");

        // 4. Custom v0.7.1 hotkey is preserved in quick_shelf.
        let custom_mig =
            migrate_from_legacy_hotkey_for_platform("Ctrl+Shift+H", None, TargetPlatform::Windows);
        assert_eq!(custom_mig.quick_shelf, "Ctrl+Shift+H");
        assert_eq!(custom_mig.copied_stack, "Alt+Shift+V");
        assert!(validate_hotkey_prefs_for_platform(&custom_mig, TargetPlatform::Windows).is_ok());

        // 5. Custom legacy hotkey colliding with default copied_stack ("Alt+Shift+V") resolves collision.
        let collided =
            migrate_from_legacy_hotkey_for_platform("Alt+Shift+V", None, TargetPlatform::Windows);
        assert_eq!(collided.quick_shelf, "Alt+Shift+V");
        assert_ne!(collided.copied_stack, "Alt+Shift+V");
        assert!(validate_hotkey_prefs_for_platform(&collided, TargetPlatform::Windows).is_ok());

        // 6. Banned legacy hotkey ("Cmd+Q" / "Super+Q") falls back to safe platform defaults.
        let banned = migrate_from_legacy_hotkey_for_platform("Cmd+Q", None, TargetPlatform::MacOs);
        assert_eq!(banned, HotkeyPrefs::default_for_platform(TargetPlatform::MacOs));
    }

    #[test]
    fn hotkey_prefs_serde_round_trips_exact_frontend_schema() {
        let prefs = HotkeyPrefs::default_for_platform(TargetPlatform::Linux);
        let json = serde_json::to_string(&prefs).expect("serialize HotkeyPrefs");
        assert!(json.contains("\"preset\":\"standard\""));
        assert!(json.contains("\"copied_stack\":\"Alt+Shift+V\""));
        assert!(json.contains("\"quick_shelf\":\"Super+Shift+V\""));
        assert!(json.contains("\"paste_next\":\"Ctrl+Alt+Shift+V\""));
        assert!(json.contains("\"main_window\":null"));
        assert!(json.contains("\"bare_digits_fast_paste\":false"));
        assert!(json.contains("\"experimental_auto_pop\":false"));

        let decoded: HotkeyPrefs = serde_json::from_str(&json).expect("deserialize HotkeyPrefs");
        assert_eq!(decoded, prefs);
    }

    #[test]
    fn hotkey_preset_id_advertisement_is_canonical_unique_and_strict() {
        let ids = HotkeyPresetId::available_ids();
        assert_eq!(ids, vec!["standard", "plain_text_purist", "stack_only"]);
        assert!(ids.len() <= 64);

        for (idx, id) in ids.iter().enumerate() {
            assert!((1..=128).contains(&id.len()));
            assert!(!id.trim().is_empty());
            assert!(!id.chars().any(char::is_control));
            assert!(!ids[..idx].contains(id));

            let parsed = HotkeyPresetId::parse_id(id).expect("parse advertised id");
            assert_eq!(parsed.as_str(), id);
            assert_eq!(
                serde_json::to_string(&parsed).expect("serialize preset"),
                format!("\"{id}\"")
            );
        }

        for invalid in [
            "",
            " ",
            "Standard",
            " standard",
            "standard ",
            "standard\n",
            "standard\0",
            "unknown_preset",
        ] {
            assert!(
                HotkeyPresetId::parse_id(invalid).is_none(),
                "must reject invalid preset id {invalid:?}"
            );
        }
    }
}
