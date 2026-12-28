//! Multi-action global hotkey preferences, validation (`CD-01`–`CD-05`), v0.7.1 legacy migration,
//! and Tauri v2 global-shortcut registration for UniSync Aether v5.1.
//!
//! Actions supported:
//! - [`HotkeyAction::CopiedStack`] — Cursor/caret-anchored Quick Copied Stack (`Alt+Shift+V`)
//! - [`HotkeyAction::QuickShelf`] — Bottom-docked visual Quick Shelf
//!   (`Alt+Shift+S` default on macOS to preserve `⇧⌘V` plain-text paste, `Command+Shift+V` in
//!   `Standard` · `Ctrl+Shift+V` Windows · `Super+Shift+V` Linux)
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
use std::sync::{Arc, OnceLock};
use std::thread::ThreadId;
use std::time::{Duration, Instant};
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
use tracing::warn;

const HOTKEY_MAIN_THREAD_TIMEOUT: Duration = Duration::from_secs(5);
const HOTKEY_SHUTDOWN_POLL_SLICE: Duration = Duration::from_millis(20);

static MAIN_THREAD_ID: OnceLock<ThreadId> = OnceLock::new();

/// Records the calling thread as Tauri's main UI thread so shortcut helpers know when
/// `app.global_shortcut()` can execute directly vs. when a background thread must dispatch
/// onto the main thread first.
pub fn mark_main_thread() {
    let _ = MAIN_THREAD_ID.set(std::thread::current().id());
}

fn is_main_thread() -> bool {
    MAIN_THREAD_ID
        .get()
        .is_some_and(|id| *id == std::thread::current().id())
}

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
    /// Returns the canonical `CD-01`–`CD-05` defaults for `platform`:
    /// - macOS: `PlainTextPurist` (`Alt+Shift+V` Stack, `Alt+Shift+S` Shelf, `Control+Shift+V`
    ///   Paste Next) so `⇧⌘V` stays free for Paste and Match Style in macOS apps.
    /// - Linux: `Standard` (`Alt+Shift+V` Stack, `Super+Shift+V` Shelf, `Ctrl+Alt+Shift+V` Paste Next)
    /// - Windows: `Standard` (`Alt+Shift+V` Stack, `Ctrl+Shift+V` Shelf, `Ctrl+Alt+Shift+V` Paste Next)
    pub fn default_for_platform(platform: TargetPlatform) -> Self {
        match platform {
            TargetPlatform::MacOs => Self::for_preset(HotkeyPresetId::PlainTextPurist, platform),
            TargetPlatform::Windows | TargetPlatform::Linux => {
                Self::for_preset(HotkeyPresetId::Standard, platform)
            }
        }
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
    let editing_key = matches!(chord.key.as_str(), "A" | "C" | "S" | "V" | "X" | "Y" | "Z");
    let primary_only = (chord.ctrl ^ chord.super_key) && !chord.shift && !chord.alt;
    let shift_typing = chord.shift
        && !chord.ctrl
        && !chord.alt
        && !chord.super_key
        && chord.key.len() == 1
        && chord.key.as_bytes()[0].is_ascii_alphanumeric();
    if editing_key && primary_only || shift_typing {
        return Err("Choose a shortcut that does not replace normal typing or editing.".into());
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
///     to the `CD-02` platform defaults (`"Super+Shift+V"` on Linux to avoid terminal paste
///     collisions, and `"Alt+Shift+S"` on macOS so `⇧⌘V` stays free for plain-text paste).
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

fn normalized_optional_chord(
    raw: &str,
    platform: TargetPlatform,
) -> Option<Option<NormalizedChord>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        Some(None)
    } else {
        parse_and_normalize_chord(trimmed, platform).ok().map(Some)
    }
}

/// Returns `true` when `prefs`'s preset-governed bindings (`copied_stack`, `quick_shelf`,
/// `paste_next`) exactly match the canonical bindings of `preset` on `platform` (comparing
/// normalized chords so equivalent modifier spellings match while any customized shortcut
/// returns `false`).
pub fn matches_canonical_preset_bindings(
    prefs: &HotkeyPrefs,
    preset: HotkeyPresetId,
    platform: TargetPlatform,
) -> bool {
    let canonical = HotkeyPrefs::for_preset(preset, platform);
    let Some(cur_stack) = normalized_optional_chord(&prefs.copied_stack, platform) else {
        return false;
    };
    let Some(can_stack) = normalized_optional_chord(&canonical.copied_stack, platform) else {
        return false;
    };
    let Some(cur_shelf) = normalized_optional_chord(&prefs.quick_shelf, platform) else {
        return false;
    };
    let Some(can_shelf) = normalized_optional_chord(&canonical.quick_shelf, platform) else {
        return false;
    };
    let Some(cur_next) = normalized_optional_chord(&prefs.paste_next, platform) else {
        return false;
    };
    let Some(can_next) = normalized_optional_chord(&canonical.paste_next, platform) else {
        return false;
    };
    cur_stack == can_stack && cur_shelf == can_shelf && cur_next == can_next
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

/// Executes a global-shortcut plugin operation strictly on Tauri's main thread so
/// `tauri-plugin-global-shortcut`'s internal mutex is NEVER acquired from a background worker
/// thread (preventing circular wait against Quit's synchronous main-thread `unregister_all`).
///
/// - Checks `shutting_down` BEFORE dispatching AND inside the main-thread closure before `op`.
/// - Executes directly when `is_on_main_thread` is `true` so main-thread callers (setup/Quit)
///   never self-deadlock on the main-thread event queue.
/// - Waits in short bounded slices when dispatched from a background worker so shutdown returns
///   promptly even if the main event loop stops pumping closures.
pub(crate) fn dispatch_shortcut_op_on_main_thread<T, D, F>(
    is_on_main_thread: bool,
    shutting_down: Option<&Arc<AtomicBool>>,
    timeout: Duration,
    enqueue_on_main: D,
    op: F,
) -> Result<T, String>
where
    T: Send + 'static,
    D: FnOnce(Box<dyn FnOnce() + Send>) -> Result<(), String>,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    let is_shutting_down = || shutting_down.is_some_and(|flag| flag.load(Ordering::Acquire));
    if is_shutting_down() {
        return Err("Desktop host is shutting down.".into());
    }

    if is_on_main_thread {
        if is_shutting_down() {
            return Err("Desktop host is shutting down.".into());
        }
        return op();
    }

    let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel::<Result<T, String>>(1);
    let shutdown_in_main = shutting_down.map(Arc::clone);
    let deadline = Instant::now() + timeout;
    // A stalled event loop can resume after both the request and its rollback
    // timed out. Never start a queued OS change after the caller's deadline.
    let dispatch_res = enqueue_on_main(Box::new(move || {
        if shutdown_in_main
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
        {
            let _ = reply_tx.send(Err("Desktop host is shutting down.".into()));
            return;
        }
        if Instant::now() >= deadline {
            let _ = reply_tx.send(Err(
                "timed out waiting for main-thread global shortcut operation".into(),
            ));
            return;
        }
        let res = op();
        let _ = reply_tx.send(res);
    }));

    if let Err(err) = dispatch_res {
        return Err(if is_shutting_down() {
            "Desktop host is shutting down.".into()
        } else {
            format!("failed dispatching global shortcut operation to main thread: {err}")
        });
    }

    loop {
        if is_shutting_down() {
            return Err("Desktop host is shutting down.".into());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("timed out waiting for main-thread global shortcut operation".into());
        }
        let slice = remaining.min(HOTKEY_SHUTDOWN_POLL_SLICE);
        match reply_rx.recv_timeout(slice) {
            Ok(res) => return res,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err(if is_shutting_down() {
                    "Desktop host is shutting down.".into()
                } else {
                    "main thread dropped global shortcut operation before completion".into()
                });
            }
        }
    }
}

/// Validates and registers all active shortcuts in `prefs` with `tauri-plugin-global-shortcut`,
/// invoking `callback(app, action)` on [`ShortcutState::Pressed`].
///
/// Validation runs **before** unregistering existing shortcuts so invalid updates (e.g. `Cmd+Q`
/// or duplicate chords) never leave the application without working hotkeys.
///
/// Direct main-thread entry point intended for Tauri `.setup(...)` on the main UI thread.
pub fn register_hotkey_prefs_on_main_thread<F>(
    app: &AppHandle,
    prefs: &HotkeyPrefs,
    callback: F,
) -> Result<HotkeyRegistrationReport, String>
where
    F: Fn(&AppHandle, HotkeyAction) + Send + Sync + 'static,
{
    mark_main_thread();
    let platform = TargetPlatform::current();
    let mut seen = std::collections::HashSet::new();
    let mut rejected = Vec::new();
    let mut prepared = Vec::new();
    for (action, raw) in prefs.bindings() {
        match validate_single_hotkey(raw, platform).and_then(|chord| {
            if !seen.insert(chord.clone()) {
                return Err(format!("Duplicate shortcut '{raw}'."));
            }
            Shortcut::from_str(&chord.to_tauri_shortcut_str()).map_err(|err| err.to_string())
        }) {
            Ok(shortcut) => prepared.push((action, raw.to_string(), shortcut)),
            Err(error) => rejected.push((action, error)),
        }
    }
    let mut report = register_prepared_on_main_thread(app, prepared, None, callback)?;
    report.failed.extend(rejected);
    Ok(report)
}

/// Validates and registers all active shortcuts in `prefs` with `tauri-plugin-global-shortcut`,
/// automatically routing background callers through `app.run_on_main_thread(...)`.
#[allow(dead_code)]
pub fn register_hotkey_prefs<F>(
    app: &AppHandle,
    prefs: &HotkeyPrefs,
    callback: F,
) -> Result<HotkeyRegistrationReport, String>
where
    F: Fn(&AppHandle, HotkeyAction) + Send + Sync + 'static,
{
    register_hotkey_prefs_inner(app, prefs, None, false, callback)
}

/// Shutdown-aware variant of [`register_hotkey_prefs`] that dispatches onto Tauri's main thread
/// BEFORE touching `app.global_shortcut()` and checks `shutting_down` both before dispatching
/// and inside the main-thread closure so background workers never hold the global-shortcut plugin
/// mutex across a main-thread dispatch.
pub fn register_hotkey_prefs_with_shutdown<F>(
    app: &AppHandle,
    prefs: &HotkeyPrefs,
    shutting_down: &Arc<AtomicBool>,
    callback: F,
) -> Result<HotkeyRegistrationReport, String>
where
    F: Fn(&AppHandle, HotkeyAction) + Send + Sync + 'static,
{
    register_hotkey_prefs_inner(app, prefs, Some(shutting_down), false, callback)
}

fn register_prepared_on_main_thread<F>(
    app: &AppHandle,
    prepared: Vec<(HotkeyAction, String, Shortcut)>,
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
    let gs = app.global_shortcut();
    gs.unregister_all()
        .map_err(|_| "Could not clear the previous global shortcuts.".to_string())?;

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

fn register_hotkey_prefs_inner<F>(
    app: &AppHandle,
    prefs: &HotkeyPrefs,
    shutting_down: Option<&Arc<AtomicBool>>,
    known_main_thread: bool,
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

    let app_for_main = app.clone();
    let shutdown_for_main = shutting_down.map(Arc::clone);
    dispatch_shortcut_op_on_main_thread(
        known_main_thread || is_main_thread(),
        shutting_down,
        HOTKEY_MAIN_THREAD_TIMEOUT,
        |task| app.run_on_main_thread(task).map_err(|e| e.to_string()),
        move || {
            register_prepared_on_main_thread(
                &app_for_main,
                prepared,
                shutdown_for_main.as_deref(),
                callback,
            )
        },
    )
}

/// Unregisters all global shortcuts currently held by UniSync strictly on Tauri's main thread.
///
/// When already running on the main thread (normal Quit / `RunEvent::Exit`), runs synchronously
/// without queuing. When invoked from a non-main thread (e.g. a fallback signal handler),
/// dispatches onto the main thread instead of acquiring the global-shortcut plugin mutex from a
/// background thread.
pub fn unregister_all_hotkeys(app: &AppHandle) {
    if is_main_thread() {
        let _ = app.global_shortcut().unregister_all();
    } else {
        let app_handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let _ = app_handle.global_shortcut().unregister_all();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_and_typing_chords_cannot_be_global_shortcuts() {
        for chord in ["Ctrl+V", "Ctrl+C", "Shift+A", "Shift+7"] {
            assert!(validate_single_hotkey(chord, TargetPlatform::Windows).is_err());
        }
        assert!(validate_single_hotkey("Cmd+V", TargetPlatform::MacOs).is_err());
        assert!(validate_single_hotkey("Ctrl+Shift+V", TargetPlatform::Windows).is_ok());
        assert!(validate_single_hotkey("Alt+Shift+S", TargetPlatform::Windows).is_ok());
    }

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
        assert_eq!(mac.preset, HotkeyPresetId::PlainTextPurist);
        assert_eq!(mac.copied_stack, "Alt+Shift+V");
        assert_eq!(mac.quick_shelf, "Alt+Shift+S");
        assert_eq!(mac.paste_next, "Control+Shift+V");
        assert_eq!(mac.main_window, None);
        assert!(validate_hotkey_prefs_for_platform(&mac, TargetPlatform::MacOs).is_ok());

        let mac_standard = HotkeyPrefs::for_preset(HotkeyPresetId::Standard, TargetPlatform::MacOs);
        assert_eq!(mac_standard.quick_shelf, "Command+Shift+V");
        assert!(validate_hotkey_prefs_for_platform(&mac_standard, TargetPlatform::MacOs).is_ok());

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

        // Reordered spelling of the current Windows Quick Shelf default.
        let mut dup = HotkeyPrefs::default_for_platform(TargetPlatform::Windows);
        dup.copied_stack = "Shift+Ctrl+v".into();
        let err = validate_hotkey_prefs_for_platform(&dup, TargetPlatform::Windows)
            .expect_err("duplicate shortcut must fail");
        assert!(err.contains("Duplicate"));
        assert!(err.contains("Quick Copied Stack"));
        assert!(err.contains("Quick Shelf"));

        // Synonym duplicates on macOS: Cmd+Shift+V == Command+Shift+V == Super+Shift+V == CommandOrControl+Shift+V
        let mut mac_dup = HotkeyPrefs::for_preset(HotkeyPresetId::Standard, TargetPlatform::MacOs);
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

        // 3. Legacy v0.7.1 default on macOS upgrades cleanly to PlainTextPurist (leaving ⇧⌘V free).
        let mac_mig = migrate_from_legacy_hotkey_for_platform(
            "CommandOrControl+Shift+V",
            None,
            TargetPlatform::MacOs,
        );
        assert_eq!(mac_mig.preset, HotkeyPresetId::PlainTextPurist);
        assert_eq!(mac_mig.quick_shelf, "Alt+Shift+S");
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

    #[test]
    fn expired_shortcut_request_cannot_change_os_bindings_when_ui_resumes() {
        let (send, receive) = std::sync::mpsc::channel();
        let called = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&called);
        let result = dispatch_shortcut_op_on_main_thread(
            false,
            None,
            Duration::ZERO,
            |task| send.send(task).map_err(|_| "queue closed".to_string()),
            move || {
                flag.store(true, Ordering::Release);
                Ok(())
            },
        );
        assert!(result.unwrap_err().contains("timed out"));
        receive.try_recv().unwrap()();
        assert!(!called.load(Ordering::Acquire));
    }

    #[test]
    fn h1_main_thread_shortcut_dispatch_prevents_plugin_mutex_shutdown_deadlock() {
        use std::sync::Mutex;

        // Faithfully simulates `tauri-plugin-global-shortcut 2.4.1` (`src/lib.rs:260-266`):
        // - The plugin owns an internal `Mutex<Vec<String>>` for registered shortcuts.
        // - If a non-main thread invokes plugin methods directly, the plugin acquires its
        //   internal mutex and synchronously blocks waiting on the main-thread queue (which
        //   deadlocks if the main thread concurrently executes Quit's `unregister_all()`).
        // - Routing ALL shortcut operations through `dispatch_shortcut_op_on_main_thread`
        //   guarantees the plugin mutex is ONLY ever touched on the main thread, eliminating
        //   circular wait across both drain-on-quit and drop-queue-on-exit shutdown orderings.
        type MainThreadTask = Box<dyn FnOnce() + Send>;

        struct SimulatedGlobalShortcutPlugin {
            main_thread_id: Mutex<Option<ThreadId>>,
            plugin_mutex: Mutex<Vec<String>>,
            main_tx: Mutex<Option<std::sync::mpsc::Sender<MainThreadTask>>>,
            off_main_mutex_acquisitions: Arc<std::sync::atomic::AtomicUsize>,
        }

        impl SimulatedGlobalShortcutPlugin {
            fn new(tx: std::sync::mpsc::Sender<MainThreadTask>) -> Self {
                Self {
                    main_thread_id: Mutex::new(None),
                    plugin_mutex: Mutex::new(vec!["Alt+Shift+V".into()]),
                    main_tx: Mutex::new(Some(tx)),
                    off_main_mutex_acquisitions: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                }
            }

            fn is_on_main(&self) -> bool {
                self.main_thread_id
                    .lock()
                    .unwrap()
                    .is_some_and(|id| id == std::thread::current().id())
            }

            fn enqueue_on_main(&self, task: MainThreadTask) -> Result<(), String> {
                let guard = self.main_tx.lock().unwrap();
                let Some(tx) = guard.as_ref() else {
                    return Err("main event loop closed".into());
                };
                tx.send(task).map_err(|_| "main event loop closed".into())
            }

            fn plugin_unregister_all(&self) {
                let on_main = self.is_on_main();
                if !on_main {
                    self.off_main_mutex_acquisitions
                        .fetch_add(1, Ordering::AcqRel);
                }
                let mut registered = self.plugin_mutex.lock().unwrap();
                if !on_main {
                    // Simulates plugin holding its internal mutex across main-thread sync!
                    let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel::<()>(1);
                    let _ = self.enqueue_on_main(Box::new(move || {
                        let _ = ack_tx.send(());
                    }));
                    let _ = ack_rx.recv();
                }
                registered.clear();
            }

            fn plugin_register(&self, bindings: Vec<String>) {
                let on_main = self.is_on_main();
                if !on_main {
                    self.off_main_mutex_acquisitions
                        .fetch_add(1, Ordering::AcqRel);
                }
                let mut registered = self.plugin_mutex.lock().unwrap();
                if !on_main {
                    let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel::<()>(1);
                    let _ = self.enqueue_on_main(Box::new(move || {
                        let _ = ack_tx.send(());
                    }));
                    let _ = ack_rx.recv();
                }
                registered.clear();
                registered.extend(bindings);
            }
        }

        // Case 1: In-flight remote worker dispatches hotkey registration onto the main queue;
        // Quit runs synchronously on the main thread BEFORE pumping the queued closure, calls
        // `unregister_all`, then pumps the queued closure (which aborts on `shutting_down`).
        // Also verifies direct main-thread registration (`.setup`) does NOT self-deadlock.
        for drain_queue_after_quit in [true, false] {
            let (main_tx, main_rx) = std::sync::mpsc::channel::<Box<dyn FnOnce() + Send>>();
            let plugin = Arc::new(SimulatedGlobalShortcutPlugin::new(main_tx));
            let shutting_down = Arc::new(AtomicBool::new(false));
            let (main_ready_tx, main_ready_rx) = std::sync::mpsc::sync_channel::<()>(1);
            let (worker_enqueued_tx, worker_enqueued_rx) = std::sync::mpsc::sync_channel::<()>(1);

            let plugin_main = Arc::clone(&plugin);
            let shutdown_main = Arc::clone(&shutting_down);
            let main_handle = std::thread::spawn(move || {
                *plugin_main.main_thread_id.lock().unwrap() = Some(std::thread::current().id());

                // Main-thread direct registration (mirrors Tauri `.setup`) must NOT self-deadlock!
                let setup_plugin = Arc::clone(&plugin_main);
                let setup_res = dispatch_shortcut_op_on_main_thread(
                    plugin_main.is_on_main(),
                    Some(&shutdown_main),
                    Duration::from_secs(2),
                    |task| plugin_main.enqueue_on_main(task),
                    move || {
                        setup_plugin.plugin_register(vec!["Alt+Shift+V".into(), "Ctrl+Shift+V".into()]);
                        Ok(2usize)
                    },
                );
                assert_eq!(setup_res.expect("main-thread setup registration"), 2);
                let _ = main_ready_tx.send(());

                // Wait until background remote worker has enqueued its registration closure.
                worker_enqueued_rx
                    .recv_timeout(Duration::from_secs(3))
                    .expect("worker must enqueue registration");

                // Quit on main thread: set shutting_down=true, then synchronously call
                // `unregister_all` on the main thread — ZERO circular wait because worker NEVER
                // acquired `plugin_mutex` off the main thread!
                shutdown_main.store(true, Ordering::SeqCst);
                plugin_main.plugin_unregister_all();

                if drain_queue_after_quit {
                    while let Ok(task) = main_rx.try_recv() {
                        task();
                    }
                } else {
                    // Simulate event loop stopping without draining queued closures.
                    let _ = plugin_main.main_tx.lock().unwrap().take();
                    drop(main_rx);
                }
            });

            main_ready_rx
                .recv_timeout(Duration::from_secs(3))
                .expect("main thread initialized");

            let plugin_worker = Arc::clone(&plugin);
            let shutdown_worker = Arc::clone(&shutting_down);
            let worker_handle = std::thread::spawn(move || {
                let p_for_op = Arc::clone(&plugin_worker);
                dispatch_shortcut_op_on_main_thread(
                    plugin_worker.is_on_main(),
                    Some(&shutdown_worker),
                    Duration::from_secs(2),
                    |task| {
                        let res = plugin_worker.enqueue_on_main(task);
                        let _ = worker_enqueued_tx.send(());
                        res
                    },
                    move || {
                        p_for_op.plugin_register(vec!["Alt+Shift+S".into()]);
                        Ok(())
                    },
                )
            });

            let worker_res = worker_handle.join().expect("worker thread panicked");
            main_handle.join().expect("main thread panicked");

            assert!(
                worker_res.is_err(),
                "remote registration racing Quit must abort cleanly with shutdown error"
            );
            assert!(
                worker_res.unwrap_err().contains("shutting down"),
                "error should reflect shutdown"
            );
            assert_eq!(
                plugin.off_main_mutex_acquisitions.load(Ordering::Acquire),
                0,
                "global-shortcut plugin mutex must NEVER be acquired from a background thread"
            );
            assert!(
                plugin.plugin_mutex.lock().unwrap().is_empty(),
                "Quit must leave zero shortcuts registered (queued op must not re-register after Quit)"
            );
        }
    }

    #[test]
    fn matches_canonical_preset_bindings_rejects_customized_chords_and_accepts_equivalent_spellings()
    {
        for platform in [
            TargetPlatform::Windows,
            TargetPlatform::MacOs,
            TargetPlatform::Linux,
        ] {
            for preset in HotkeyPresetId::ALL {
                let canonical = HotkeyPrefs::for_preset(*preset, platform);
                assert!(
                    matches_canonical_preset_bindings(&canonical, *preset, platform),
                    "canonical {preset:?} on {platform:?} must match itself"
                );
            }
        }

        // Equivalent modifier spelling still matches canonical Standard on Windows.
        let mut alt_spelling =
            HotkeyPrefs::for_preset(HotkeyPresetId::Standard, TargetPlatform::Windows);
        alt_spelling.quick_shelf = "Shift+Control+v".into();
        alt_spelling.main_window = Some("Ctrl+Alt+Shift+U".into());
        assert!(matches_canonical_preset_bindings(
            &alt_spelling,
            HotkeyPresetId::Standard,
            TargetPlatform::Windows
        ));

        // Any customized preset binding MUST NOT match canonical Standard.
        let mut custom_shelf =
            HotkeyPrefs::for_preset(HotkeyPresetId::Standard, TargetPlatform::Windows);
        custom_shelf.quick_shelf = "Alt+Shift+S".into();
        assert!(!matches_canonical_preset_bindings(
            &custom_shelf,
            HotkeyPresetId::Standard,
            TargetPlatform::Windows
        ));

        let mut custom_stack =
            HotkeyPrefs::for_preset(HotkeyPresetId::Standard, TargetPlatform::Windows);
        custom_stack.copied_stack = "Alt+Shift+C".into();
        assert!(!matches_canonical_preset_bindings(
            &custom_stack,
            HotkeyPresetId::Standard,
            TargetPlatform::Windows
        ));

        let mut custom_next =
            HotkeyPrefs::for_preset(HotkeyPresetId::Standard, TargetPlatform::Windows);
        custom_next.paste_next = "Ctrl+Alt+Shift+N".into();
        assert!(!matches_canonical_preset_bindings(
            &custom_next,
            HotkeyPresetId::Standard,
            TargetPlatform::Windows
        ));
    }
}
