//! Linux overlay windowing, cursor/active-window anchoring, and honest X11 vs. Wayland
//! capability resolution.
//!
//! All data types, Wayland compositor detection, `WM_CLASS` parsing, `PATH` binary probing,
//! and capability resolution are compiled unconditionally across platforms so unit tests run
//! everywhere without requiring a live X11/Wayland session.
//!
//! Live pure-Rust `x11rb` 0.13 runtime calls (`query_pointer`, `_NET_ACTIVE_WINDOW`,
//! `WM_CLASS`, `_NET_WM_NAME`, and EWMH overlay hints) are gated under
//! `#[cfg(target_os = "linux")]`.

use crate::state::detect_display_backend_from_env;
use crate::DisplayBackend;
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::path::Path;

/// Identified Linux Wayland compositor family.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WaylandCompositor {
    /// wlroots-compatible compositors (Hyprland, Sway, River, Niri, Wayfire, Labwc)
    /// supporting `zwlr_layer_shell_v1` and virtual keyboard (`wtype`).
    Wlroots { name: String },
    /// KDE Plasma KWin (supports `zwlr_layer_shell_v1`; blocks synthetic `wtype` input).
    #[serde(rename = "kde_kwin")]
    KdeKWin,
    /// GNOME Shell / Mutter (forbids client positioning, `zwlr_layer_shell_v1`, and `wtype`).
    GnomeMutter,
    /// System76 COSMIC Wayland compositor (supports `zwlr_layer_shell_v1`; copy-only paste).
    Cosmic,
    /// Unrecognized Wayland compositor with an optional raw desktop environment hint.
    Unknown { hint: Option<String> },
}

/// Overlay anchoring strategy available on the current Linux session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinuxOverlayAnchorStrategy {
    /// Exact virtual-desktop cursor coordinates (X11 via `x11rb::query_pointer`).
    CursorPoint,
    /// Compositor-managed overlay via `zwlr_layer_shell_v1` centered/docked on the active output.
    LayerShellCentered,
    /// Transient top-level fallback centered on the active output (e.g. GNOME Mutter).
    CompositorCenteredFallback,
}

/// Available synthetic `Ctrl+V` auto-paste backend on Linux.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinuxAutoPasteBackend {
    /// X11 `xdotool key --clearmodifiers ctrl+v`.
    Xdotool,
    /// Wayland wlroots virtual-keyboard `wtype`.
    Wtype,
    /// Auto-paste unavailable (copy-only mode; user presses `Ctrl+V`).
    Unavailable,
}

/// Truthful auto-paste capability metadata for Linux overlay footers and settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinuxAutoPasteCapability {
    pub can_auto_paste: bool,
    pub backend: LinuxAutoPasteBackend,
    pub footer_label: String,
    pub reason: Option<String>,
}

impl LinuxAutoPasteCapability {
    /// Formats a truthful footer action label for an optional foreground application name
    /// (e.g. `"↵ Paste → VS Code"` when auto-paste is supported, or `"↵ Copy"` otherwise).
    pub fn footer_label_for_app(&self, target_app: Option<&str>) -> String {
        if self.can_auto_paste {
            if let Some(app) = target_app.map(str::trim).filter(|s| !s.is_empty()) {
                return format!("{} → {app}", self.footer_label);
            }
        }
        self.footer_label.clone()
    }
}

/// Active X11 window metadata for focus restoration and `"Paste → <App>"` labeling.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinuxWindowInfo {
    pub window_id: u32,
    pub app_name: String,
    pub wm_class: Option<String>,
    pub wm_instance: Option<String>,
    pub window_title: Option<String>,
}

/// Full Linux overlay capability report so UI surfaces never over-promise positioning or paste.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinuxOverlayCapabilities {
    pub display_backend: DisplayBackend,
    pub wayland_compositor: Option<WaylandCompositor>,
    pub supports_cursor_positioning: bool,
    pub supports_layer_shell: bool,
    pub anchor_strategy: LinuxOverlayAnchorStrategy,
    pub auto_paste: LinuxAutoPasteCapability,
    pub fallback_note: Option<String>,
}

/// Combined cursor anchor, active window info, and truthful capabilities for a Linux summon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinuxCursorAnchor {
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub active_window: Option<LinuxWindowInfo>,
    pub strategy: LinuxOverlayAnchorStrategy,
    pub capabilities: LinuxOverlayCapabilities,
}

fn non_empty_trimmed(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

/// Detects the active Linux Wayland compositor family from standard session environment values.
///
/// Prioritizes live compositor IPC environment variables (`HYPRLAND_INSTANCE_SIGNATURE`,
/// `SWAYSOCK`, `NIRI_SOCKET`), then inspects colon-delimited desktop identifiers
/// (`XDG_CURRENT_DESKTOP`, `XDG_SESSION_DESKTOP`, `DESKTOP_SESSION`).
pub fn detect_wayland_compositor_from_env(
    xdg_current_desktop: Option<&str>,
    xdg_session_desktop: Option<&str>,
    desktop_session: Option<&str>,
    hyprland_instance_signature: Option<&str>,
    swaysock: Option<&str>,
    niri_socket: Option<&str>,
) -> WaylandCompositor {
    if non_empty_trimmed(hyprland_instance_signature).is_some() {
        return WaylandCompositor::Wlroots {
            name: "Hyprland".into(),
        };
    }
    if non_empty_trimmed(swaysock).is_some() {
        return WaylandCompositor::Wlroots {
            name: "Sway".into(),
        };
    }
    if non_empty_trimmed(niri_socket).is_some() {
        return WaylandCompositor::Wlroots {
            name: "Niri".into(),
        };
    }

    let sources = [
        non_empty_trimmed(xdg_current_desktop),
        non_empty_trimmed(xdg_session_desktop),
        non_empty_trimmed(desktop_session),
    ];

    // Pass 1: match specific compositor names before generic `wlroots` or distro-branded tokens
    // so compound values like `labwc:wlroots` or `ubuntu:GNOME` classify accurately.
    for raw in sources.iter().flatten() {
        for token in raw.split(':').map(str::trim).filter(|t| !t.is_empty()) {
            let lower = token.to_ascii_lowercase();
            if lower == "hyprland" || lower.starts_with("hyprland-") || lower.starts_with("hyprland_")
            {
                return WaylandCompositor::Wlroots {
                    name: "Hyprland".into(),
                };
            }
            if lower == "sway" || lower.starts_with("sway-") || lower.starts_with("sway_") {
                return WaylandCompositor::Wlroots {
                    name: "Sway".into(),
                };
            }
            if lower == "river" || lower.starts_with("river-") || lower.starts_with("river_") {
                return WaylandCompositor::Wlroots {
                    name: "River".into(),
                };
            }
            if lower == "niri" || lower.starts_with("niri-") || lower.starts_with("niri_") {
                return WaylandCompositor::Wlroots {
                    name: "Niri".into(),
                };
            }
            if lower == "wayfire" || lower.starts_with("wayfire-") || lower.starts_with("wayfire_")
            {
                return WaylandCompositor::Wlroots {
                    name: "Wayfire".into(),
                };
            }
            if lower == "labwc" || lower.starts_with("labwc-") || lower.starts_with("labwc_") {
                return WaylandCompositor::Wlroots {
                    name: "Labwc".into(),
                };
            }
            if lower == "cosmic" || lower.starts_with("cosmic-") || lower.starts_with("cosmic_") {
                return WaylandCompositor::Cosmic;
            }
            if lower == "kde" || lower.contains("plasma") || lower.contains("kwin") {
                return WaylandCompositor::KdeKWin;
            }
            if lower == "gnome" || lower.contains("gnome") || lower.contains("mutter") {
                return WaylandCompositor::GnomeMutter;
            }
        }
    }

    // Pass 2: generic `wlroots` or Ubuntu GNOME session names when no specific token matched.
    for raw in sources.iter().flatten() {
        for token in raw.split(':').map(str::trim).filter(|t| !t.is_empty()) {
            let lower = token.to_ascii_lowercase();
            if lower == "wlroots" || lower.contains("wlroots") {
                return WaylandCompositor::Wlroots {
                    name: "wlroots".into(),
                };
            }
            if lower == "ubuntu" || lower.starts_with("ubuntu-") {
                return WaylandCompositor::GnomeMutter;
            }
        }
    }

    let hint = sources.into_iter().flatten().next().map(str::to_owned);
    WaylandCompositor::Unknown { hint }
}

/// Detects the current process's Wayland compositor from live environment variables.
pub fn detect_wayland_compositor() -> WaylandCompositor {
    let xdg_current = std::env::var("XDG_CURRENT_DESKTOP").ok();
    let xdg_session = std::env::var("XDG_SESSION_DESKTOP").ok();
    let desktop_session = std::env::var("DESKTOP_SESSION").ok();
    let hyprland_sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok();
    let swaysock = std::env::var("SWAYSOCK").ok();
    let niri_socket = std::env::var("NIRI_SOCKET").ok();
    detect_wayland_compositor_from_env(
        xdg_current.as_deref(),
        xdg_session.as_deref(),
        desktop_session.as_deref(),
        hyprland_sig.as_deref(),
        swaysock.as_deref(),
        niri_socket.as_deref(),
    )
}

/// Resolves honest Linux overlay positioning and auto-paste capabilities from display backend,
/// Wayland compositor, and binary availability.
///
/// Guarantees UI truthfulness:
/// - X11 supports cursor positioning; auto-paste requires `xdotool` on `PATH`.
/// - wlroots Wayland supports `zwlr_layer_shell_v1` centered/docked anchoring; auto-paste
///   requires `wtype` on `PATH`.
/// - KDE Plasma KWin supports `zwlr_layer_shell_v1` but blocks `wtype` -> copy-only (`↵ Copy`).
/// - GNOME Mutter forbids client positioning, layer-shell, and `wtype` -> centered fallback +
///   copy-only (`↵ Copy`).
/// - COSMIC supports layer-shell anchoring but restricts synthetic keystroke injection -> copy-only.
/// - Unknown Wayland compositors default conservatively to centered fallback + copy-only.
pub fn resolve_overlay_capabilities_with(
    display_backend: DisplayBackend,
    wayland_compositor: Option<WaylandCompositor>,
    has_xdotool: bool,
    has_wtype: bool,
) -> LinuxOverlayCapabilities {
    match display_backend {
        DisplayBackend::X11 => {
            let auto_paste = if has_xdotool {
                LinuxAutoPasteCapability {
                    can_auto_paste: true,
                    backend: LinuxAutoPasteBackend::Xdotool,
                    footer_label: "↵ Paste".into(),
                    reason: None,
                }
            } else {
                LinuxAutoPasteCapability {
                    can_auto_paste: false,
                    backend: LinuxAutoPasteBackend::Unavailable,
                    footer_label: "↵ Copy".into(),
                    reason: Some(
                        "Install xdotool for automatic paste on X11, or press Ctrl+V.".into(),
                    ),
                }
            };
            LinuxOverlayCapabilities {
                display_backend: DisplayBackend::X11,
                wayland_compositor: None,
                supports_cursor_positioning: true,
                supports_layer_shell: false,
                anchor_strategy: LinuxOverlayAnchorStrategy::CursorPoint,
                auto_paste,
                fallback_note: None,
            }
        }
        DisplayBackend::Wayland => {
            let compositor =
                wayland_compositor.unwrap_or(WaylandCompositor::Unknown { hint: None });
            match &compositor {
                WaylandCompositor::Wlroots { name } => {
                    let auto_paste = if has_wtype {
                        LinuxAutoPasteCapability {
                            can_auto_paste: true,
                            backend: LinuxAutoPasteBackend::Wtype,
                            footer_label: "↵ Paste".into(),
                            reason: None,
                        }
                    } else {
                        LinuxAutoPasteCapability {
                            can_auto_paste: false,
                            backend: LinuxAutoPasteBackend::Unavailable,
                            footer_label: "↵ Copy".into(),
                            reason: Some(format!(
                                "Install wtype for automatic paste on {name} (Wayland), or press Ctrl+V."
                            )),
                        }
                    };
                    LinuxOverlayCapabilities {
                        display_backend: DisplayBackend::Wayland,
                        wayland_compositor: Some(compositor.clone()),
                        supports_cursor_positioning: false,
                        supports_layer_shell: true,
                        anchor_strategy: LinuxOverlayAnchorStrategy::LayerShellCentered,
                        auto_paste,
                        fallback_note: Some(format!(
                            "Wayland ({name}) positions overlays via layer-shell rather than global cursor coordinates."
                        )),
                    }
                }
                WaylandCompositor::KdeKWin => LinuxOverlayCapabilities {
                    display_backend: DisplayBackend::Wayland,
                    wayland_compositor: Some(compositor),
                    supports_cursor_positioning: false,
                    supports_layer_shell: true,
                    anchor_strategy: LinuxOverlayAnchorStrategy::LayerShellCentered,
                    auto_paste: LinuxAutoPasteCapability {
                        can_auto_paste: false,
                        backend: LinuxAutoPasteBackend::Unavailable,
                        footer_label: "↵ Copy".into(),
                        reason: Some(
                            "KDE Plasma Wayland (KWin) restricts synthetic Ctrl+V injection; clips copy so you can press Ctrl+V.".into(),
                        ),
                    },
                    fallback_note: Some(
                        "KDE Plasma Wayland positions overlays via layer-shell centered on the active output.".into(),
                    ),
                },
                WaylandCompositor::GnomeMutter => LinuxOverlayCapabilities {
                    display_backend: DisplayBackend::Wayland,
                    wayland_compositor: Some(compositor),
                    supports_cursor_positioning: false,
                    supports_layer_shell: false,
                    anchor_strategy: LinuxOverlayAnchorStrategy::CompositorCenteredFallback,
                    auto_paste: LinuxAutoPasteCapability {
                        can_auto_paste: false,
                        backend: LinuxAutoPasteBackend::Unavailable,
                        footer_label: "↵ Copy".into(),
                        reason: Some(
                            "GNOME Wayland (Mutter) restricts synthetic Ctrl+V injection; clips copy so you can press Ctrl+V.".into(),
                        ),
                    },
                    fallback_note: Some(
                        "GNOME Wayland forbids client cursor positioning and layer-shell; overlays open centered on the active output.".into(),
                    ),
                },
                WaylandCompositor::Cosmic => LinuxOverlayCapabilities {
                    display_backend: DisplayBackend::Wayland,
                    wayland_compositor: Some(compositor),
                    supports_cursor_positioning: false,
                    supports_layer_shell: true,
                    anchor_strategy: LinuxOverlayAnchorStrategy::LayerShellCentered,
                    auto_paste: LinuxAutoPasteCapability {
                        can_auto_paste: false,
                        backend: LinuxAutoPasteBackend::Unavailable,
                        footer_label: "↵ Copy".into(),
                        reason: Some(
                            "COSMIC Wayland restricts synthetic Ctrl+V injection; clips copy so you can press Ctrl+V.".into(),
                        ),
                    },
                    fallback_note: Some(
                        "COSMIC Wayland positions overlays via layer-shell centered on the active output.".into(),
                    ),
                },
                WaylandCompositor::Unknown { .. } => LinuxOverlayCapabilities {
                    display_backend: DisplayBackend::Wayland,
                    wayland_compositor: Some(compositor),
                    supports_cursor_positioning: false,
                    supports_layer_shell: false,
                    anchor_strategy: LinuxOverlayAnchorStrategy::CompositorCenteredFallback,
                    auto_paste: LinuxAutoPasteCapability {
                        can_auto_paste: false,
                        backend: LinuxAutoPasteBackend::Unavailable,
                        footer_label: "↵ Copy".into(),
                        reason: Some(
                            "Wayland compositor could not be verified for auto-paste; clips copy so you can press Ctrl+V.".into(),
                        ),
                    },
                    fallback_note: Some(
                        "Wayland compositor capabilities are unverified; overlays open centered on the active output.".into(),
                    ),
                },
            }
        }
    }
}

/// Detects the current process's overlay positioning and auto-paste capabilities from the
/// active display environment and `PATH`.
pub fn detect_overlay_capabilities() -> LinuxOverlayCapabilities {
    let display_backend = detect_display_backend_from_env(
        std::env::var_os("WAYLAND_DISPLAY").as_deref(),
        std::env::var_os("DISPLAY").as_deref(),
    )
    .unwrap_or(DisplayBackend::X11);
    let wayland_compositor = match display_backend {
        DisplayBackend::Wayland => Some(detect_wayland_compositor()),
        DisplayBackend::X11 => None,
    };
    let path_env = std::env::var_os("PATH");
    let has_xdotool = command_exists_in_path("xdotool", path_env.as_deref());
    let has_wtype = command_exists_in_path("wtype", path_env.as_deref());
    resolve_overlay_capabilities_with(display_backend, wayland_compositor, has_xdotool, has_wtype)
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && (meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// Returns `true` if `binary` exists as an executable regular file in any directory of `path_env`.
///
/// Rejects empty names or names containing path separators so callers cannot inadvertently probe
/// outside `PATH`.
pub fn command_exists_in_path(binary: &str, path_env: Option<&OsStr>) -> bool {
    if binary.is_empty()
        || binary.trim().is_empty()
        || binary == "."
        || binary == ".."
        || binary.contains('/')
        || binary.contains('\\')
    {
        return false;
    }
    let Some(path_env) = path_env.filter(|p| !p.is_empty()) else {
        return false;
    };
    for dir in std::env::split_paths(path_env) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        if is_executable_file(&dir.join(binary)) {
            return true;
        }
    }
    false
}

fn lookup_known_app_name(token: &str) -> Option<&'static str> {
    match token.to_ascii_lowercase().as_str() {
        "code" | "code-oss" | "com.visualstudio.code" => Some("VS Code"),
        "code-insiders" | "code - insiders" => Some("VS Code Insiders"),
        "vscodium" | "codium" | "com.vscodium.codium" => Some("VSCodium"),
        "cursor" => Some("Cursor"),
        "zed" | "dev.zed.zed" => Some("Zed"),
        "google-chrome"
        | "google-chrome-stable"
        | "google-chrome-beta"
        | "google-chrome-unstable"
        | "com.google.chrome" => Some("Chrome"),
        "chromium" | "chromium-browser" | "org.chromium.chromium" => Some("Chromium"),
        "firefox" | "firefox-esr" | "firefox-developer-edition" | "org.mozilla.firefox" => {
            Some("Firefox")
        }
        "brave-browser" | "com.brave.browser" => Some("Brave"),
        "microsoft-edge" | "microsoft-edge-stable" | "com.microsoft.edge" => Some("Microsoft Edge"),
        "slack" | "com.slack.slack" => Some("Slack"),
        "discord" | "com.discordapp.discord" => Some("Discord"),
        "telegramdesktop" | "telegram-desktop" | "org.telegram.desktop" => Some("Telegram"),
        "signal" | "org.signal.signal" => Some("Signal"),
        "obsidian" | "md.obsidian.obsidian" => Some("Obsidian"),
        "alacritty" => Some("Alacritty"),
        "kitty" => Some("Kitty"),
        "wezterm" | "org.wezfurlong.wezterm" => Some("WezTerm"),
        "ghostty" | "com.mitchellh.ghostty" => Some("Ghostty"),
        "gnome-terminal" | "gnome-terminal-server" => Some("Terminal"),
        "org.gnome.console" | "kgx" => Some("Console"),
        "konsole" | "org.kde.konsole" => Some("Konsole"),
        "xterm" => Some("XTerm"),
        "org.gnome.nautilus" | "nautilus" => Some("Nautilus"),
        "org.kde.dolphin" | "dolphin" => Some("Dolphin"),
        "thunar" => Some("Thunar"),
        "nemo" => Some("Nemo"),
        "jetbrains-idea" | "jetbrains-idea-ce" => Some("IntelliJ IDEA"),
        "jetbrains-rustrover" => Some("RustRover"),
        "jetbrains-webstorm" => Some("WebStorm"),
        "jetbrains-pycharm" | "jetbrains-pycharm-ce" => Some("PyCharm"),
        "1password" | "com.1password.1password" => Some("1Password"),
        "bitwarden" | "com.bitwarden.desktop" => Some("Bitwarden"),
        "keepassxc" | "org.keepassxc.keepassxc" => Some("KeePassXC"),
        "libreoffice-writer" => Some("LibreOffice Writer"),
        "libreoffice-calc" => Some("LibreOffice Calc"),
        "libreoffice-impress" => Some("LibreOffice Impress"),
        "soffice.bin" | "libreoffice" => Some("LibreOffice"),
        "thunderbird" | "org.mozilla.thunderbird" => Some("Thunderbird"),
        "gimp" | "gimp-2.10" | "org.gimp.gimp" => Some("GIMP"),
        "inkscape" | "org.inkscape.inkscape" => Some("Inkscape"),
        "blender" | "org.blender.blender" => Some("Blender"),
        "spotify" | "com.spotify.client" => Some("Spotify"),
        _ => None,
    }
}

fn format_friendly_app_token(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Check exact match FIRST so real Flatpak app IDs ending in `.desktop`
    // (such as `com.bitwarden.desktop` or `org.telegram.desktop`) resolve directly.
    if let Some(known) = lookup_known_app_name(trimmed) {
        return Some(known.to_string());
    }

    let without_desktop = if let Some(stem) = trimmed
        .strip_suffix(".desktop")
        .or_else(|| trimmed.strip_suffix(".DESKTOP"))
    {
        if let Some(known) = lookup_known_app_name(stem) {
            return Some(known.to_string());
        }
        // `com.acme.desktop` has 1 dot left after stripping `.desktop`; extract `acme` cleanly.
        if stem.matches('.').count() == 1 {
            stem.rsplit('.')
                .find(|part| !part.trim().is_empty())
                .unwrap_or(stem)
                .trim()
        } else {
            stem
        }
    } else {
        trimmed
    };

    if let Some(known) = lookup_known_app_name(without_desktop) {
        return Some(known.to_string());
    }

    // Reverse-DNS / Flatpak application ID (e.g. `org.gnome.Nautilus`, `io.github.foo.MyApp`).
    let segment = if without_desktop.matches('.').count() >= 2 {
        without_desktop
            .rsplit('.')
            .find(|part| !part.trim().is_empty())
            .unwrap_or(without_desktop)
            .trim()
    } else {
        without_desktop
    };

    if let Some(known) = lookup_known_app_name(segment) {
        return Some(known.to_string());
    }

    if segment.is_empty() {
        return None;
    }

    // Preserve intentional mixed casing (e.g. `Nautilus`, `TextEditor`, `KeePassXC`, `WezTerm`).
    let has_upper = segment.chars().any(|c| c.is_uppercase());
    if has_upper && !segment.contains('-') && !segment.contains('_') {
        return Some(segment.to_string());
    }

    // Humanize lowercase or hyphen/underscore-delimited identifiers (`my-cool_app` -> `My Cool App`).
    let words: Vec<String> = segment
        .split(['-', '_'])
        .filter(|w| !w.is_empty())
        .map(|word| {
            if word.chars().any(|c| c.is_uppercase()) {
                word.to_string()
            } else {
                let mut chars = word.chars();
                match chars.next() {
                    Some(first) => {
                        let mut out = String::with_capacity(word.len());
                        out.extend(first.to_uppercase());
                        out.push_str(chars.as_str());
                        out
                    }
                    None => String::new(),
                }
            }
        })
        .collect();

    if words.is_empty() {
        None
    } else {
        Some(words.join(" "))
    }
}

/// Parses a raw X11 `WM_CLASS` property (`instance\0class\0`) into
/// `(wm_instance, wm_class, friendly_app_name)`.
///
/// Examples:
/// - `b"code\0Code\0"` -> `(Some("code"), Some("Code"), Some("VS Code"))`
/// - `b"nautilus\0org.gnome.Nautilus\0"` -> `(Some("nautilus"), Some("org.gnome.Nautilus"), Some("Nautilus"))`
/// - `b"\0Chromium\0"` -> `(None, Some("Chromium"), Some("Chromium"))`
/// - `b""` / `b"\0\0"` -> `(None, None, None)`
pub fn parse_wm_class_property(raw: &[u8]) -> (Option<String>, Option<String>, Option<String>) {
    if raw.is_empty() {
        return (None, None, None);
    }

    let mut parts = raw.split(|&b| b == 0);
    let clean_part = |bytes: Option<&[u8]>| -> Option<String> {
        let slice = bytes?;
        let s = String::from_utf8_lossy(slice).trim().to_string();
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    };

    let wm_instance = clean_part(parts.next());
    let wm_class = clean_part(parts.next());

    let friendly = wm_class
        .as_deref()
        .and_then(format_friendly_app_token)
        .or_else(|| wm_instance.as_deref().and_then(format_friendly_app_token));

    (wm_instance, wm_class, friendly)
}

#[cfg(any(target_os = "linux", test))]
fn decode_x11_text_property(raw: &[u8]) -> Option<String> {
    let bytes = match raw.iter().position(|&b| b == 0) {
        Some(idx) => &raw[..idx],
        None => raw,
    };
    let text = String::from_utf8_lossy(bytes).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

#[cfg(target_os = "linux")]
mod x11_runtime {
    use super::{
        decode_x11_text_property, detect_overlay_capabilities, parse_wm_class_property,
        LinuxCursorAnchor, LinuxOverlayAnchorStrategy, LinuxWindowInfo,
    };
    use crate::{DisplayBackend, LinuxPlatformError};
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{
        Atom, AtomEnum, ClientMessageEvent, ConnectionExt, EventMask, PropMode, Window,
    };
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as WrapperConnectionExt;
    use x11rb::{CURRENT_TIME, NONE};

    fn connect_x11() -> Result<(RustConnection, Window), LinuxPlatformError> {
        let (conn, screen_num) = x11rb::connect(None).map_err(|e| {
            LinuxPlatformError::BackendUnavailable(format!("cannot connect to X11 display: {e}"))
        })?;
        let root = conn
            .setup()
            .roots
            .get(screen_num)
            .ok_or_else(|| {
                LinuxPlatformError::BackendUnavailable(format!(
                    "invalid X11 screen index {screen_num}"
                ))
            })?
            .root;
        Ok((conn, root))
    }

    fn intern_atom(conn: &RustConnection, name: &str) -> Result<Atom, LinuxPlatformError> {
        let reply = conn
            .intern_atom(false, name.as_bytes())
            .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("x11 intern {name}: {e}")))?
            .reply()
            .map_err(|e| {
                LinuxPlatformError::BackendUnavailable(format!("x11 intern reply {name}: {e}"))
            })?;
        Ok(reply.atom)
    }

    fn read_active_window(
        conn: &RustConnection,
        root: Window,
    ) -> Result<Option<u32>, LinuxPlatformError> {
        let net_active_window = intern_atom(conn, "_NET_ACTIVE_WINDOW")?;
        let reply = conn
            .get_property(false, root, net_active_window, AtomEnum::ANY, 0, 1)
            .map_err(|e| {
                LinuxPlatformError::BackendUnavailable(format!(
                    "x11 get_property _NET_ACTIVE_WINDOW: {e}"
                ))
            })?
            .reply()
            .map_err(|e| {
                LinuxPlatformError::BackendUnavailable(format!(
                    "x11 get_property _NET_ACTIVE_WINDOW reply: {e}"
                ))
            })?;
        if reply.type_ == NONE {
            return Ok(None);
        }
        Ok(reply
            .value32()
            .and_then(|mut it| it.next())
            .filter(|&win| win != NONE))
    }

    fn read_window_title(conn: &RustConnection, window_id: Window) -> Option<String> {
        if let (Ok(net_wm_name), Ok(utf8_string)) = (
            intern_atom(conn, "_NET_WM_NAME"),
            intern_atom(conn, "UTF8_STRING"),
        ) {
            let utf8_title = conn
                .get_property(false, window_id, net_wm_name, utf8_string, 0, 1024)
                .ok()
                .and_then(|c| c.reply().ok())
                .filter(|r| r.type_ != NONE)
                .and_then(|r| decode_x11_text_property(&r.value));
            if utf8_title.is_some() {
                return utf8_title;
            }
        }

        conn.get_property(false, window_id, AtomEnum::WM_NAME, AtomEnum::ANY, 0, 1024)
            .ok()
            .and_then(|c| c.reply().ok())
            .filter(|r| r.type_ != NONE)
            .and_then(|r| decode_x11_text_property(&r.value))
    }

    fn read_active_window_info(
        conn: &RustConnection,
        root: Window,
    ) -> Result<Option<LinuxWindowInfo>, LinuxPlatformError> {
        let Some(window_id) = read_active_window(conn, root)? else {
            return Ok(None);
        };

        let (wm_instance, wm_class, friendly_name) = match conn
            .get_property(false, window_id, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256)
            .ok()
            .and_then(|c| c.reply().ok())
        {
            Some(reply) if reply.type_ != NONE && !reply.value.is_empty() => {
                parse_wm_class_property(&reply.value)
            }
            _ => (None, None, None),
        };

        let window_title = read_window_title(conn, window_id);
        let app_name = friendly_name
            .or_else(|| wm_class.clone())
            .or_else(|| wm_instance.clone())
            .or_else(|| window_title.clone())
            .unwrap_or_else(|| "Active Window".to_string());

        Ok(Some(LinuxWindowInfo {
            window_id,
            app_name,
            wm_class,
            wm_instance,
            window_title,
        }))
    }

    /// Queries the global pointer coordinates `(root_x, root_y)` on the active X11 display via
    /// pure-Rust `x11rb` (`<0.5ms`, zero subprocesses).
    pub fn get_x11_cursor_pos() -> Result<(i32, i32), LinuxPlatformError> {
        let (conn, root) = connect_x11()?;
        let reply = conn
            .query_pointer(root)
            .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("x11 query_pointer: {e}")))?
            .reply()
            .map_err(|e| {
                LinuxPlatformError::BackendUnavailable(format!("x11 query_pointer reply: {e}"))
            })?;
        Ok((i32::from(reply.root_x), i32::from(reply.root_y)))
    }

    /// Reads the root window's `_NET_ACTIVE_WINDOW` XID (`None` if unset or `0`).
    pub fn get_x11_active_window() -> Result<Option<u32>, LinuxPlatformError> {
        let (conn, root) = connect_x11()?;
        read_active_window(&conn, root)
    }

    /// Reads the active X11 window's ID, `WM_CLASS`, friendly app name, and `_NET_WM_NAME`
    /// (`UTF8_STRING` with legacy `WM_NAME` fallback).
    pub fn get_x11_active_window_info() -> Result<Option<LinuxWindowInfo>, LinuxPlatformError> {
        let (conn, root) = connect_x11()?;
        read_active_window_info(&conn, root)
    }

    /// Sends an EWMH `_NET_ACTIVE_WINDOW` client message to the root window to restore keyboard
    /// focus to `window_id` after dismissing an overlay.
    pub fn restore_x11_active_window(window_id: u32) -> Result<(), LinuxPlatformError> {
        if window_id == NONE {
            return Err(LinuxPlatformError::InvalidPayload(
                "X11 window_id must be non-zero".into(),
            ));
        }
        let (conn, root) = connect_x11()?;
        let net_active_window = intern_atom(&conn, "_NET_ACTIVE_WINDOW")?;
        let event = ClientMessageEvent::new(
            32,
            window_id,
            net_active_window,
            [1u32, CURRENT_TIME, 0, 0, 0],
        );
        conn.send_event(
            false,
            root,
            EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
            event,
        )
        .map_err(|e| {
            LinuxPlatformError::BackendUnavailable(format!("x11 send _NET_ACTIVE_WINDOW: {e}"))
        })?;
        conn.flush()
            .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("x11 flush: {e}")))?;
        Ok(())
    }

    /// Configures an X11 overlay window with `_NET_WM_WINDOW_TYPE_UTILITY` and `_NET_WM_STATE`
    /// (`ABOVE`, `SKIP_TASKBAR`, `SKIP_PAGER`) hints, sending EWMH state client messages as well
    /// so already-mapped windows update immediately.
    pub fn configure_x11_overlay_window(window_id: u32) -> Result<(), LinuxPlatformError> {
        if window_id == NONE {
            return Err(LinuxPlatformError::InvalidPayload(
                "X11 window_id must be non-zero".into(),
            ));
        }
        let (conn, root) = connect_x11()?;
        let net_wm_window_type = intern_atom(&conn, "_NET_WM_WINDOW_TYPE")?;
        let net_wm_window_type_utility = intern_atom(&conn, "_NET_WM_WINDOW_TYPE_UTILITY")?;
        let net_wm_state = intern_atom(&conn, "_NET_WM_STATE")?;
        let net_wm_state_above = intern_atom(&conn, "_NET_WM_STATE_ABOVE")?;
        let net_wm_state_skip_taskbar = intern_atom(&conn, "_NET_WM_STATE_SKIP_TASKBAR")?;
        let net_wm_state_skip_pager = intern_atom(&conn, "_NET_WM_STATE_SKIP_PAGER")?;

        conn.change_property32(
            PropMode::REPLACE,
            window_id,
            net_wm_window_type,
            AtomEnum::ATOM,
            &[net_wm_window_type_utility],
        )
        .map_err(|e| {
            LinuxPlatformError::BackendUnavailable(format!("x11 set _NET_WM_WINDOW_TYPE: {e}"))
        })?;

        conn.change_property32(
            PropMode::REPLACE,
            window_id,
            net_wm_state,
            AtomEnum::ATOM,
            &[
                net_wm_state_above,
                net_wm_state_skip_taskbar,
                net_wm_state_skip_pager,
            ],
        )
        .map_err(|e| {
            LinuxPlatformError::BackendUnavailable(format!("x11 set _NET_WM_STATE: {e}"))
        })?;

        // Also send EWMH `_NET_WM_STATE_ADD` (`1`) messages so WMs apply the hints if the window
        // is already mapped.
        let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        let msg_above_taskbar = ClientMessageEvent::new(
            32,
            window_id,
            net_wm_state,
            [1u32, net_wm_state_above, net_wm_state_skip_taskbar, 1, 0],
        );
        conn.send_event(false, root, mask, msg_above_taskbar)
            .map_err(|e| {
                LinuxPlatformError::BackendUnavailable(format!(
                    "x11 send _NET_WM_STATE (above/skip_taskbar): {e}"
                ))
            })?;

        let msg_pager = ClientMessageEvent::new(
            32,
            window_id,
            net_wm_state,
            [1u32, net_wm_state_skip_pager, 0, 1, 0],
        );
        conn.send_event(false, root, mask, msg_pager).map_err(|e| {
            LinuxPlatformError::BackendUnavailable(format!(
                "x11 send _NET_WM_STATE (skip_pager): {e}"
            ))
        })?;

        conn.flush()
            .map_err(|e| LinuxPlatformError::BackendUnavailable(format!("x11 flush: {e}")))?;
        Ok(())
    }

    /// Captures the current Linux cursor anchor, active window metadata (on X11), and truthful
    /// display/auto-paste capabilities.
    ///
    /// On X11, queries the live cursor position and `_NET_ACTIVE_WINDOW` over a single `x11rb`
    /// connection. On Wayland, never fabricates cursor coordinates and returns the compositor's
    /// honest centered/layer-shell fallback metadata.
    pub fn get_linux_cursor_anchor() -> LinuxCursorAnchor {
        let capabilities = detect_overlay_capabilities();
        match capabilities.display_backend {
            DisplayBackend::X11 => {
                if let Ok((conn, root)) = connect_x11() {
                    let cursor = conn
                        .query_pointer(root)
                        .ok()
                        .and_then(|c| c.reply().ok())
                        .map(|r| (i32::from(r.root_x), i32::from(r.root_y)));
                    let active_window = read_active_window_info(&conn, root).ok().flatten();
                    let strategy = if cursor.is_some() {
                        capabilities.anchor_strategy
                    } else {
                        LinuxOverlayAnchorStrategy::CompositorCenteredFallback
                    };
                    LinuxCursorAnchor {
                        x: cursor.map(|(x, _)| x),
                        y: cursor.map(|(_, y)| y),
                        active_window,
                        strategy,
                        capabilities,
                    }
                } else {
                    LinuxCursorAnchor {
                        x: None,
                        y: None,
                        active_window: None,
                        strategy: LinuxOverlayAnchorStrategy::CompositorCenteredFallback,
                        capabilities,
                    }
                }
            }
            DisplayBackend::Wayland => LinuxCursorAnchor {
                x: None,
                y: None,
                active_window: None,
                strategy: capabilities.anchor_strategy,
                capabilities,
            },
        }
    }
}

#[cfg(target_os = "linux")]
pub use x11_runtime::{
    configure_x11_overlay_window, get_linux_cursor_anchor, get_x11_active_window,
    get_x11_active_window_info, get_x11_cursor_pos, restore_x11_active_window,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use tempfile::TempDir;

    #[test]
    fn detects_all_wayland_compositors_from_env() {
        // IPC socket / signature vars take highest priority
        assert_eq!(
            detect_wayland_compositor_from_env(
                Some("GNOME"),
                None,
                None,
                Some("deadbeef_123"),
                None,
                None,
            ),
            WaylandCompositor::Wlroots {
                name: "Hyprland".into()
            }
        );
        assert_eq!(
            detect_wayland_compositor_from_env(
                None,
                None,
                None,
                None,
                Some("/run/user/1000/sway-ipc.sock"),
                None,
            ),
            WaylandCompositor::Wlroots {
                name: "Sway".into()
            }
        );
        assert_eq!(
            detect_wayland_compositor_from_env(
                None,
                None,
                None,
                None,
                None,
                Some("/run/user/1000/niri.sock"),
            ),
            WaylandCompositor::Wlroots {
                name: "Niri".into()
            }
        );

        // wlroots family via XDG desktop variables
        assert_eq!(
            detect_wayland_compositor_from_env(Some("Hyprland"), None, None, None, None, None),
            WaylandCompositor::Wlroots {
                name: "Hyprland".into()
            }
        );
        assert_eq!(
            detect_wayland_compositor_from_env(Some("sway"), None, None, None, None, None),
            WaylandCompositor::Wlroots {
                name: "Sway".into()
            }
        );
        assert_eq!(
            detect_wayland_compositor_from_env(Some("river"), None, None, None, None, None),
            WaylandCompositor::Wlroots {
                name: "River".into()
            }
        );
        assert_eq!(
            detect_wayland_compositor_from_env(None, Some("niri"), None, None, None, None),
            WaylandCompositor::Wlroots {
                name: "Niri".into()
            }
        );
        assert_eq!(
            detect_wayland_compositor_from_env(None, None, Some("wayfire"), None, None, None),
            WaylandCompositor::Wlroots {
                name: "Wayfire".into()
            }
        );
        assert_eq!(
            detect_wayland_compositor_from_env(
                Some("wlroots:labwc"),
                None,
                None,
                None,
                None,
                None
            ),
            WaylandCompositor::Wlroots {
                name: "Labwc".into()
            }
        );
        assert_eq!(
            detect_wayland_compositor_from_env(Some("wlroots"), None, None, None, None, None),
            WaylandCompositor::Wlroots {
                name: "wlroots".into()
            }
        );

        // KDE KWin
        assert_eq!(
            detect_wayland_compositor_from_env(Some("KDE"), Some("plasma"), None, None, None, None),
            WaylandCompositor::KdeKWin
        );
        assert_eq!(
            detect_wayland_compositor_from_env(
                None,
                Some("plasmawayland"),
                None,
                None,
                None,
                None
            ),
            WaylandCompositor::KdeKWin
        );

        // GNOME Mutter (including Ubuntu & Pop!_OS GNOME)
        assert_eq!(
            detect_wayland_compositor_from_env(
                Some("ubuntu:GNOME"),
                Some("ubuntu"),
                None,
                None,
                None,
                None
            ),
            WaylandCompositor::GnomeMutter
        );
        assert_eq!(
            detect_wayland_compositor_from_env(
                None,
                None,
                Some("gnome-wayland"),
                None,
                None,
                None
            ),
            WaylandCompositor::GnomeMutter
        );
        assert_eq!(
            detect_wayland_compositor_from_env(None, Some("ubuntu"), None, None, None, None),
            WaylandCompositor::GnomeMutter
        );

        // System76 COSMIC
        assert_eq!(
            detect_wayland_compositor_from_env(Some("COSMIC"), None, None, None, None, None),
            WaylandCompositor::Cosmic
        );
        assert_eq!(
            detect_wayland_compositor_from_env(
                None,
                Some("cosmic-wayland"),
                None,
                None,
                None,
                None
            ),
            WaylandCompositor::Cosmic
        );

        // Unknown with and without hint
        assert_eq!(
            detect_wayland_compositor_from_env(Some("weston"), None, None, None, None, None),
            WaylandCompositor::Unknown {
                hint: Some("weston".into())
            }
        );
        assert_eq!(
            detect_wayland_compositor_from_env(Some("  "), Some(""), None, Some(""), None, None),
            WaylandCompositor::Unknown { hint: None }
        );
    }

    #[test]
    fn resolves_honest_capability_matrix_for_x11_and_wayland() {
        // 1. X11 with xdotool present
        let x11_ok = resolve_overlay_capabilities_with(DisplayBackend::X11, None, true, false);
        assert_eq!(x11_ok.display_backend, DisplayBackend::X11);
        assert_eq!(x11_ok.wayland_compositor, None);
        assert!(x11_ok.supports_cursor_positioning);
        assert!(!x11_ok.supports_layer_shell);
        assert_eq!(
            x11_ok.anchor_strategy,
            LinuxOverlayAnchorStrategy::CursorPoint
        );
        assert!(x11_ok.auto_paste.can_auto_paste);
        assert_eq!(x11_ok.auto_paste.backend, LinuxAutoPasteBackend::Xdotool);
        assert_eq!(x11_ok.auto_paste.footer_label, "↵ Paste");
        assert_eq!(
            x11_ok.auto_paste.footer_label_for_app(Some("VS Code")),
            "↵ Paste → VS Code"
        );
        assert_eq!(x11_ok.auto_paste.reason, None);
        assert_eq!(x11_ok.fallback_note, None);

        // 2. X11 without xdotool (even if wtype is present) -> truthful copy-only
        let x11_no_tool = resolve_overlay_capabilities_with(
            DisplayBackend::X11,
            Some(WaylandCompositor::GnomeMutter),
            false,
            true,
        );
        assert_eq!(x11_no_tool.wayland_compositor, None);
        assert!(x11_no_tool.supports_cursor_positioning);
        assert!(!x11_no_tool.auto_paste.can_auto_paste);
        assert_eq!(
            x11_no_tool.auto_paste.backend,
            LinuxAutoPasteBackend::Unavailable
        );
        assert_eq!(x11_no_tool.auto_paste.footer_label, "↵ Copy");
        assert_eq!(
            x11_no_tool.auto_paste.footer_label_for_app(Some("VS Code")),
            "↵ Copy"
        );
        assert!(x11_no_tool
            .auto_paste
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("xdotool"));

        // 3. Wayland wlroots (Hyprland) with wtype present
        let hypr_ok = resolve_overlay_capabilities_with(
            DisplayBackend::Wayland,
            Some(WaylandCompositor::Wlroots {
                name: "Hyprland".into(),
            }),
            true,
            true,
        );
        assert!(!hypr_ok.supports_cursor_positioning);
        assert!(hypr_ok.supports_layer_shell);
        assert_eq!(
            hypr_ok.anchor_strategy,
            LinuxOverlayAnchorStrategy::LayerShellCentered
        );
        assert!(hypr_ok.auto_paste.can_auto_paste);
        assert_eq!(hypr_ok.auto_paste.backend, LinuxAutoPasteBackend::Wtype);
        assert_eq!(hypr_ok.auto_paste.footer_label, "↵ Paste");
        assert!(hypr_ok.fallback_note.is_some());

        // 4. Wayland wlroots (Sway) without wtype -> truthful copy-only
        let sway_no_wtype = resolve_overlay_capabilities_with(
            DisplayBackend::Wayland,
            Some(WaylandCompositor::Wlroots {
                name: "Sway".into(),
            }),
            true,
            false,
        );
        assert!(sway_no_wtype.supports_layer_shell);
        assert!(!sway_no_wtype.auto_paste.can_auto_paste);
        assert_eq!(
            sway_no_wtype.auto_paste.backend,
            LinuxAutoPasteBackend::Unavailable
        );
        assert_eq!(sway_no_wtype.auto_paste.footer_label, "↵ Copy");
        assert!(sway_no_wtype
            .auto_paste
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("wtype"));

        // 5. KDE KWin: layer-shell supported, but copy-only even when wtype & xdotool exist
        let kde = resolve_overlay_capabilities_with(
            DisplayBackend::Wayland,
            Some(WaylandCompositor::KdeKWin),
            true,
            true,
        );
        assert!(!kde.supports_cursor_positioning);
        assert!(kde.supports_layer_shell);
        assert_eq!(
            kde.anchor_strategy,
            LinuxOverlayAnchorStrategy::LayerShellCentered
        );
        assert!(!kde.auto_paste.can_auto_paste);
        assert_eq!(kde.auto_paste.backend, LinuxAutoPasteBackend::Unavailable);
        assert_eq!(kde.auto_paste.footer_label, "↵ Copy");
        assert!(kde.fallback_note.is_some());

        // 6. GNOME Mutter: no cursor positioning, no layer-shell, copy-only even when wtype exists
        let gnome = resolve_overlay_capabilities_with(
            DisplayBackend::Wayland,
            Some(WaylandCompositor::GnomeMutter),
            true,
            true,
        );
        assert!(!gnome.supports_cursor_positioning);
        assert!(!gnome.supports_layer_shell);
        assert_eq!(
            gnome.anchor_strategy,
            LinuxOverlayAnchorStrategy::CompositorCenteredFallback
        );
        assert!(!gnome.auto_paste.can_auto_paste);
        assert_eq!(gnome.auto_paste.backend, LinuxAutoPasteBackend::Unavailable);
        assert_eq!(gnome.auto_paste.footer_label, "↵ Copy");
        assert!(gnome
            .fallback_note
            .as_deref()
            .unwrap_or_default()
            .contains("GNOME"));

        // 7. COSMIC: layer-shell centered, truthful copy-only
        let cosmic = resolve_overlay_capabilities_with(
            DisplayBackend::Wayland,
            Some(WaylandCompositor::Cosmic),
            true,
            true,
        );
        assert!(!cosmic.supports_cursor_positioning);
        assert!(cosmic.supports_layer_shell);
        assert_eq!(
            cosmic.anchor_strategy,
            LinuxOverlayAnchorStrategy::LayerShellCentered
        );
        assert!(!cosmic.auto_paste.can_auto_paste);
        assert_eq!(cosmic.auto_paste.footer_label, "↵ Copy");

        // 8. Unknown Wayland (and None compositor normalized to Unknown)
        let unknown = resolve_overlay_capabilities_with(DisplayBackend::Wayland, None, true, true);
        assert_eq!(
            unknown.wayland_compositor,
            Some(WaylandCompositor::Unknown { hint: None })
        );
        assert!(!unknown.supports_cursor_positioning);
        assert!(!unknown.supports_layer_shell);
        assert_eq!(
            unknown.anchor_strategy,
            LinuxOverlayAnchorStrategy::CompositorCenteredFallback
        );
        assert!(!unknown.auto_paste.can_auto_paste);
        assert_eq!(unknown.auto_paste.footer_label, "↵ Copy");
    }

    #[test]
    fn parses_wm_class_properties_and_normalizes_friendly_app_names() {
        assert_eq!(
            parse_wm_class_property(b"code\0Code\0"),
            (
                Some("code".into()),
                Some("Code".into()),
                Some("VS Code".into()),
            )
        );
        assert_eq!(
            parse_wm_class_property(b"nautilus\0org.gnome.Nautilus\0"),
            (
                Some("nautilus".into()),
                Some("org.gnome.Nautilus".into()),
                Some("Nautilus".into()),
            )
        );
        assert_eq!(
            parse_wm_class_property(b"navigator\0firefox\0"),
            (
                Some("navigator".into()),
                Some("firefox".into()),
                Some("Firefox".into()),
            )
        );
        assert_eq!(
            parse_wm_class_property(b"google-chrome\0Google-chrome"),
            (
                Some("google-chrome".into()),
                Some("Google-chrome".into()),
                Some("Chrome".into()),
            )
        );
        assert_eq!(
            parse_wm_class_property(b"org.wezfurlong.wezterm\0org.wezfurlong.wezterm\0"),
            (
                Some("org.wezfurlong.wezterm".into()),
                Some("org.wezfurlong.wezterm".into()),
                Some("WezTerm".into()),
            )
        );
        // Reverse-DNS app not in explicit table preserves CamelCase leaf segment
        assert_eq!(
            parse_wm_class_property(b"text-editor\0org.gnome.TextEditor\0"),
            (
                Some("text-editor".into()),
                Some("org.gnome.TextEditor".into()),
                Some("TextEditor".into()),
            )
        );
        // Hyphenated/underscored generic name gets humanized
        assert_eq!(
            parse_wm_class_property(b"foo\0com.example.my-cool_tool\0"),
            (
                Some("foo".into()),
                Some("com.example.my-cool_tool".into()),
                Some("My Cool Tool".into()),
            )
        );
        // Empty instance, populated class
        assert_eq!(
            parse_wm_class_property(b"\0Chromium\0"),
            (None, Some("Chromium".into()), Some("Chromium".into()))
        );
        // Instance only (missing class)
        assert_eq!(
            parse_wm_class_property(b"alacritty\0"),
            (Some("alacritty".into()), None, Some("Alacritty".into()))
        );
        // `.desktop` suffix stripped
        assert_eq!(
            parse_wm_class_property(b"obsidian\0md.obsidian.Obsidian.desktop\0"),
            (
                Some("obsidian".into()),
                Some("md.obsidian.Obsidian.desktop".into()),
                Some("Obsidian".into()),
            )
        );
        // Empty / NUL-only / whitespace-only edge cases
        assert_eq!(parse_wm_class_property(b""), (None, None, None));
        assert_eq!(parse_wm_class_property(b"\0\0"), (None, None, None));
        assert_eq!(parse_wm_class_property(b"   \0 \t \0"), (None, None, None));

        // Invalid UTF-8 does not panic
        let (_, cls, friendly) = parse_wm_class_property(b"inst\0My\xffApp\0");
        assert!(cls.is_some());
        assert!(friendly.is_some());

        // Additional real-world Linux desktop & password-manager WM_CLASS mappings
        assert_eq!(
            parse_wm_class_property(b"gnome-terminal-server\0Gnome-terminal\0").2,
            Some("Terminal".into())
        );
        assert_eq!(
            parse_wm_class_property(b"keepassxc\0org.keepassxc.KeePassXC\0").2,
            Some("KeePassXC".into())
        );
        assert_eq!(
            parse_wm_class_property(b"bitwarden\0com.bitwarden.desktop\0").2,
            Some("Bitwarden".into())
        );
        assert_eq!(
            parse_wm_class_property(b"telegram\0org.telegram.desktop\0").2,
            Some("Telegram".into())
        );
        assert_eq!(
            parse_wm_class_property(b"firefox\0firefox.desktop\0").2,
            Some("Firefox".into())
        );
        assert_eq!(
            parse_wm_class_property(b"acme\0com.acme.desktop\0").2,
            Some("Acme".into())
        );
        assert_eq!(
            parse_wm_class_property(b"jetbrains-rustrover\0jetbrains-rustrover\0").2,
            Some("RustRover".into())
        );
        assert_eq!(
            parse_wm_class_property(b"customapp\0customapp\0").2,
            Some("Customapp".into())
        );
    }

    #[test]
    fn footer_label_for_app_handles_blank_and_unavailable_states() {
        let caps = resolve_overlay_capabilities_with(DisplayBackend::X11, None, true, false);
        assert_eq!(caps.auto_paste.footer_label_for_app(None), "↵ Paste");
        assert_eq!(caps.auto_paste.footer_label_for_app(Some("   ")), "↵ Paste");
        assert_eq!(
            caps.auto_paste.footer_label_for_app(Some("  Alacritty ")),
            "↵ Paste → Alacritty"
        );

        let gnome = resolve_overlay_capabilities_with(
            DisplayBackend::Wayland,
            Some(WaylandCompositor::GnomeMutter),
            true,
            true,
        );
        assert_eq!(
            gnome.auto_paste.footer_label_for_app(Some("Alacritty")),
            "↵ Copy"
        );
    }

    #[test]
    fn detect_overlay_capabilities_smoke_preserves_invariants() {
        let caps = detect_overlay_capabilities();
        match caps.display_backend {
            DisplayBackend::X11 => {
                assert!(caps.supports_cursor_positioning);
                assert!(!caps.supports_layer_shell);
                assert_eq!(caps.wayland_compositor, None);
                assert_eq!(caps.anchor_strategy, LinuxOverlayAnchorStrategy::CursorPoint);
            }
            DisplayBackend::Wayland => {
                assert!(!caps.supports_cursor_positioning);
                assert!(caps.wayland_compositor.is_some());
            }
        }
    }

    #[test]
    fn decodes_x11_text_properties_cleanly() {
        assert_eq!(
            decode_x11_text_property(b"main.rs - Visual Studio Code\0trailing"),
            Some("main.rs - Visual Studio Code".into())
        );
        assert_eq!(decode_x11_text_property(b"   \0"), None);
        assert_eq!(decode_x11_text_property(b""), None);
    }

    #[test]
    fn probes_commands_in_path_safely() {
        let dir1 = TempDir::new().expect("tempdir 1");
        let dir2 = TempDir::new().expect("tempdir 2");

        // Directory with the binary's name must NOT match as an executable file
        std::fs::create_dir(dir1.path().join("xdotool")).expect("create subdir named xdotool");

        let tool_path = dir2.path().join("xdotool");
        std::fs::write(&tool_path, b"#!/bin/sh\nexit 0\n").expect("write dummy xdotool");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&tool_path).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&tool_path, perms).unwrap();

            // Non-executable file must NOT match on Unix
            let non_exec = dir2.path().join("wtype");
            std::fs::write(&non_exec, b"not executable").unwrap();
            let mut ne_perms = std::fs::metadata(&non_exec).unwrap().permissions();
            ne_perms.set_mode(0o644);
            std::fs::set_permissions(&non_exec, ne_perms).unwrap();
        }

        let joined: OsString =
            std::env::join_paths([dir1.path(), dir2.path()]).expect("join_paths");
        assert!(command_exists_in_path("xdotool", Some(joined.as_os_str())));
        assert!(!command_exists_in_path("wtype", Some(joined.as_os_str())));

        // Empty / invalid binary names or missing PATH return false
        assert!(!command_exists_in_path("", Some(joined.as_os_str())));
        assert!(!command_exists_in_path("   ", Some(joined.as_os_str())));
        assert!(!command_exists_in_path(".", Some(joined.as_os_str())));
        assert!(!command_exists_in_path("..", Some(joined.as_os_str())));
        assert!(!command_exists_in_path(
            "bin/xdotool",
            Some(joined.as_os_str())
        ));
        assert!(!command_exists_in_path(
            "bin\\xdotool",
            Some(joined.as_os_str())
        ));
        assert!(!command_exists_in_path("xdotool", None));
        assert!(!command_exists_in_path("xdotool", Some(OsStr::new(""))));
    }

    #[test]
    fn serde_roundtrips_all_overlay_types() {
        let caps = resolve_overlay_capabilities_with(
            DisplayBackend::Wayland,
            Some(WaylandCompositor::Wlroots {
                name: "Hyprland".into(),
            }),
            false,
            true,
        );
        let anchor = LinuxCursorAnchor {
            x: Some(1280),
            y: Some(720),
            active_window: Some(LinuxWindowInfo {
                window_id: 0x0400_0007,
                app_name: "VS Code".into(),
                wm_class: Some("Code".into()),
                wm_instance: Some("code".into()),
                window_title: Some("window.rs — unisync".into()),
            }),
            strategy: LinuxOverlayAnchorStrategy::LayerShellCentered,
            capabilities: caps,
        };

        let json = serde_json::to_string(&anchor).expect("serialize LinuxCursorAnchor");
        let decoded: LinuxCursorAnchor =
            serde_json::from_str(&json).expect("deserialize LinuxCursorAnchor");
        assert_eq!(decoded, anchor);

        // Verify KdeKWin & DisplayBackend serde roundtrips too
        let kde_caps = resolve_overlay_capabilities_with(
            DisplayBackend::Wayland,
            Some(WaylandCompositor::KdeKWin),
            false,
            false,
        );
        let kde_json = serde_json::to_string(&kde_caps).expect("serialize KDE capabilities");
        assert!(kde_json.contains("\"kde_kwin\""));
        assert!(kde_json.contains("\"wayland\""));
        let kde_decoded: LinuxOverlayCapabilities =
            serde_json::from_str(&kde_json).expect("deserialize KDE capabilities");
        assert_eq!(kde_decoded, kde_caps);
    }
}
