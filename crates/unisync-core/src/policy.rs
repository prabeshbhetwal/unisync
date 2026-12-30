use serde::{Deserialize, Serialize};
use unisync_protocol::{ColorInfo, PasteType, PlatformKind};

/// Cross-platform clipboard origin markers set on UniSync's own writes to prevent echo loops.
pub const ORIGIN_MARKER_MACOS: &str = "com.unisync.origin";
pub const ORIGIN_MARKER_WINDOWS: &str = "UniSyncOrigin";
pub const ORIGIN_MARKER_MIME: &str = "application/x-unisync-origin";

/// Metadata collected from the OS pasteboard prior to reading payload bytes.
#[derive(Debug, Clone, Default)]
pub struct ClipboardProbe {
    pub platform: Option<PlatformKind>,
    /// Advertised UTI / Win32 format names / MIME targets.
    pub advertised_formats: Vec<String>,
    /// On Windows: parsed DWORD value of `CanIncludeInClipboardHistory` if present (`Some(0)` blocks capture).
    pub win_can_include_in_history: Option<u32>,
    /// On Android: `ClipDescription.EXTRA_IS_SENSITIVE == true`.
    pub android_is_sensitive: bool,
    /// Explicit staging for a destination outside the personal Circle.
    pub local_only: bool,
    pub source_app_id: Option<String>,
    pub source_app_name: Option<String>,
}

/// Policy decision for an observed OS clipboard event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureDecision {
    /// Ignore completely (self-write, concealed/password manager, or excluded source app).
    Ignore { reason: &'static str },
    /// Capture and sync to all active circle peers.
    CaptureAll,
    /// Capture locally and sync only to peers NOT matching the excluded platform family
    /// (e.g., Apple Universal Clipboard items skip Apple peers to prevent ping-pong loops).
    CaptureSkippingApplePeers,
    /// Capture locally without broadcasting to remote peers (e.g., remote-desktop owner).
    CaptureLocalOnly,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PrivacyPolicyConfig {
    /// Exact app bundle IDs / process names excluded from capture.
    pub excluded_app_ids: Vec<String>,
    /// Case-insensitive substring patterns matching source app display names.
    pub excluded_app_substrings: Vec<String>,
    /// Master pause switch for clipboard monitoring.
    pub capture_enabled: bool,
}

impl PrivacyPolicyConfig {
    pub fn default_enabled() -> Self {
        Self {
            excluded_app_ids: Vec::new(),
            excluded_app_substrings: Vec::new(),
            capture_enabled: true,
        }
    }
}

/// Evaluates loop-prevention, password-manager concealment, Apple Universal Clipboard
/// conflict rules, and user source-app exclusions BEFORE reading sensitive clipboard bytes.
pub fn evaluate_capture_policy(
    probe: &ClipboardProbe,
    config: &PrivacyPolicyConfig,
) -> CaptureDecision {
    if !config.capture_enabled {
        return CaptureDecision::Ignore {
            reason: "capture_disabled",
        };
    }

    // 1. Self-write origin marker check (highest priority)
    for fmt in &probe.advertised_formats {
        if fmt == ORIGIN_MARKER_MACOS
            || fmt == ORIGIN_MARKER_WINDOWS
            || fmt.eq_ignore_ascii_case(ORIGIN_MARKER_MIME)
        {
            return CaptureDecision::Ignore {
                reason: "self_origin_marker",
            };
        }
    }

    // 2. Password manager & OS concealed/transient markers across all OSes
    if probe.android_is_sensitive {
        return CaptureDecision::Ignore {
            reason: "android_sensitive_flag",
        };
    }
    if probe.win_can_include_in_history == Some(0) {
        return CaptureDecision::Ignore {
            reason: "windows_history_excluded",
        };
    }
    for fmt in &probe.advertised_formats {
        if is_concealed_format(fmt) {
            return CaptureDecision::Ignore {
                reason: "concealed_or_password_manager",
            };
        }
    }

    // 3. User-configured per-app exclusion list
    if let Some(app_id) = &probe.source_app_id {
        if config
            .excluded_app_ids
            .iter()
            .any(|e| e.eq_ignore_ascii_case(app_id))
        {
            return CaptureDecision::Ignore {
                reason: "excluded_app_id",
            };
        }
    }
    if let Some(app_name) = &probe.source_app_name {
        let lower = app_name.to_lowercase();
        for pat in &config.excluded_app_substrings {
            let trimmed = pat.trim().to_lowercase();
            if !trimmed.is_empty() && lower.contains(&trimmed) {
                return CaptureDecision::Ignore {
                    reason: "excluded_app_substring",
                };
            }
        }
    }

    if probe.local_only {
        return CaptureDecision::CaptureLocalOnly;
    }

    // 4. Remote desktop / Apple Universal Clipboard loop-avoidance rules
    // The Windows reader includes this format only when its DWORD disallows sync.
    if probe.platform == Some(PlatformKind::Windows)
        && probe
            .advertised_formats
            .iter()
            .any(|fmt| fmt == "CanUploadToCloudClipboard")
    {
        return CaptureDecision::CaptureLocalOnly;
    }
    for fmt in &probe.advertised_formats {
        if fmt == "dyn.com.rustdesk.owner" {
            return CaptureDecision::CaptureLocalOnly;
        }
        if fmt == "com.apple.is-remote-clipboard"
            || fmt == "com.apple.coredevice.dtpasteboardd.sync"
        {
            return CaptureDecision::CaptureSkippingApplePeers;
        }
    }

    CaptureDecision::CaptureAll
}

fn is_concealed_format(fmt: &str) -> bool {
    matches!(
        fmt,
        // macOS NSPasteboard conventions (1Password, Bitwarden, KeePassXC, Apple Passwords)
        "org.nspasteboard.ConcealedType"
            | "org.nspasteboard.TransientType"
            | "org.nspasteboard.AutoGeneratedType"
            | "com.agilebits.onepassword"
            | "de.petermaurer.TransientPasteboardType"
            // Windows password-manager & clipboard-history privacy formats
            | "ExcludeClipboardContentFromMonitorProcessing"
            | "Clipboard Viewer Ignore"
            // Linux / KDE / Wayland password-manager hint
            | "x-kde-passwordManagerHint"
    )
}

/// Classifies a plain text string as URL, Color, Code Snippet, or plain Text.
pub fn classify_text(text: &str) -> (PasteType, bool, Option<String>, Option<ColorInfo>) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return (PasteType::Text, false, None, None);
    }

    // 1. Color check (#RGB, #RRGGBB, #RRGGBBAA, rgb(...))
    if let Some(color) = parse_color(trimmed) {
        return (PasteType::Color, false, None, Some(color));
    }

    // 2. Single-line URL check (case-insensitive scheme with non-empty host/body)
    if !trimmed.contains(char::is_whitespace) && trimmed.len() <= 4096 {
        let lower = trimmed.to_ascii_lowercase();
        let has_valid_url = lower
            .strip_prefix("https://")
            .or_else(|| lower.strip_prefix("http://"))
            .or_else(|| lower.strip_prefix("ftp://"))
            .is_some_and(|rest| {
                let host = rest.split('/').next().unwrap_or("");
                !host.is_empty() && !host.starts_with('.')
            })
            || lower
                .strip_prefix("mailto:")
                .is_some_and(|rest| rest.contains('@') && rest.len() >= 3);
        if has_valid_url {
            return (PasteType::Url, false, None, None);
        }
    }

    // 3. Heuristic code-snippet classification
    if let Some(lang) = detect_code_snippet(trimmed) {
        return (PasteType::Text, true, Some(lang.to_string()), None);
    }

    (PasteType::Text, false, None, None)
}

/// Parses `#RGB`, `#RRGGBB`, `#RRGGBBAA`, or `rgb(r, g, b)` into normalized `ColorInfo`.
pub fn parse_color(input: &str) -> Option<ColorInfo> {
    let s = input.trim();
    if let Some(hex_part) = s.strip_prefix('#') {
        match hex_part.len() {
            3 if hex_part.chars().all(|c| c.is_ascii_hexdigit()) => {
                let r = u8::from_str_radix(&hex_part[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex_part[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex_part[2..3], 16).ok()? * 17;
                return Some(ColorInfo {
                    r,
                    g,
                    b,
                    a: 255,
                    hex: format!("#{r:02X}{g:02X}{b:02X}"),
                });
            }
            6 if hex_part.chars().all(|c| c.is_ascii_hexdigit()) => {
                let r = u8::from_str_radix(&hex_part[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex_part[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex_part[4..6], 16).ok()?;
                return Some(ColorInfo {
                    r,
                    g,
                    b,
                    a: 255,
                    hex: format!("#{r:02X}{g:02X}{b:02X}"),
                });
            }
            8 if hex_part.chars().all(|c| c.is_ascii_hexdigit()) => {
                let r = u8::from_str_radix(&hex_part[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex_part[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex_part[4..6], 16).ok()?;
                let a = u8::from_str_radix(&hex_part[6..8], 16).ok()?;
                return Some(ColorInfo {
                    r,
                    g,
                    b,
                    a,
                    hex: format!("#{r:02X}{g:02X}{b:02X}{a:02X}"),
                });
            }
            _ => return None,
        }
    }
    if let Some(inner) = s.strip_prefix("rgb(").and_then(|v| v.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(',').map(|p| p.trim()).collect();
        if parts.len() == 3 {
            let r: u8 = parts[0].parse().ok()?;
            let g: u8 = parts[1].parse().ok()?;
            let b: u8 = parts[2].parse().ok()?;
            return Some(ColorInfo {
                r,
                g,
                b,
                a: 255,
                hex: format!("#{r:02X}{g:02X}{b:02X}"),
            });
        }
    }
    None
}

fn detect_code_snippet(text: &str) -> Option<&'static str> {
    // JSON object/array
    if ((text.starts_with('{') && text.ends_with('}'))
        || (text.starts_with('[') && text.ends_with(']')))
        && serde_json::from_str::<serde_json::Value>(text).is_ok()
    {
        return Some("json");
    }

    let lines: Vec<&str> = text.lines().collect();
    let multi = lines.len() >= 2;
    let first = lines.first().copied().unwrap_or("");

    if first.starts_with("#!/") {
        return Some("shell");
    }
    if text.contains("fn ") && (text.contains("->") || text.contains("let mut ") || text.contains("pub fn ")) {
        return Some("rust");
    }
    if (text.contains("def ") && text.contains(':')) || (multi && text.contains("import ") && text.contains("def ")) {
        return Some("python");
    }
    if (text.contains("const ") && text.contains("=>"))
        || (text.contains("function ") && text.contains('(') && (text.contains('{') || text.contains("=>")))
        || (text.contains("interface ") && text.contains('{'))
    {
        return Some("typescript");
    }
    if text.contains("SELECT ") && text.contains(" FROM ") {
        return Some("sql");
    }
    if (text.contains("func ") && text.contains("->")) || text.contains("import SwiftUI") {
        return Some("swift");
    }
    if text.contains("fun ") && (text.contains("val ") || text.contains("override fun ")) {
        return Some("kotlin");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_blocks_self_markers_passwords_and_exclusions() {
        let mut cfg = PrivacyPolicyConfig::default_enabled();
        cfg.excluded_app_substrings.push("KeePass".into());

        // Self-write blocked
        let self_probe = ClipboardProbe {
            advertised_formats: vec![ORIGIN_MARKER_MACOS.into(), "public.utf8-plain-text".into()],
            ..Default::default()
        };
        assert_eq!(
            evaluate_capture_policy(&self_probe, &cfg),
            CaptureDecision::Ignore {
                reason: "self_origin_marker"
            }
        );

        // 1Password / concealed blocked
        let pw_probe = ClipboardProbe {
            advertised_formats: vec!["org.nspasteboard.ConcealedType".into()],
            ..Default::default()
        };
        assert_eq!(
            evaluate_capture_policy(&pw_probe, &cfg),
            CaptureDecision::Ignore {
                reason: "concealed_or_password_manager"
            }
        );

        // Windows CanIncludeInClipboardHistory = 0 blocked
        let win_pw = ClipboardProbe {
            win_can_include_in_history: Some(0),
            ..Default::default()
        };
        assert_eq!(
            evaluate_capture_policy(&win_pw, &cfg),
            CaptureDecision::Ignore {
                reason: "windows_history_excluded"
            }
        );

        // Apple Universal Clipboard skips Apple peers
        let uc = ClipboardProbe {
            advertised_formats: vec!["com.apple.is-remote-clipboard".into()],
            ..Default::default()
        };
        assert_eq!(
            evaluate_capture_policy(&uc, &cfg),
            CaptureDecision::CaptureSkippingApplePeers
        );

        // User app exclusion works case-insensitively
        let excl = ClipboardProbe {
            source_app_name: Some("KeePassXC".into()),
            ..Default::default()
        };
        assert_eq!(
            evaluate_capture_policy(&excl, &cfg),
            CaptureDecision::Ignore {
                reason: "excluded_app_substring"
            }
        );
    }

    #[test]
    fn text_classifier_detects_url_color_and_code() {
        assert_eq!(classify_text("https://github.com/prabeshbhetwal/unisync").0, PasteType::Url);
        let (t, _, _, c) = classify_text("#3b82f6");
        assert_eq!(t, PasteType::Color);
        assert_eq!(c.unwrap().hex, "#3B82F6");

        let (t, is_code, lang, _) = classify_text("pub fn main() -> Result<(), ()> {\n    Ok(())\n}");
        assert_eq!(t, PasteType::Text);
        assert!(is_code);
        assert_eq!(lang.as_deref(), Some("rust"));

        // Case-insensitive URL schemes & bare-scheme rejection
        assert_eq!(classify_text("HTTPS://Example.COM/docs").0, PasteType::Url);
        assert_eq!(classify_text("http://").0, PasteType::Text);
        assert_eq!(classify_text("mailto:").0, PasteType::Text);

        // Plain English mentioning "function" or "interface" must not classify as TypeScript
        let (t_prose, code_prose, _, _) =
            classify_text("The user interface and function work cleanly across devices.");
        assert_eq!(t_prose, PasteType::Text);
        assert!(!code_prose);
    }

    #[test]
    fn excluded_app_ids_match_case_insensitively() {
        let mut cfg = PrivacyPolicyConfig::default_enabled();
        cfg.excluded_app_ids.push("com.AgileBits.OnePassword7".into());
        let probe = ClipboardProbe {
            source_app_id: Some("com.agilebits.onepassword7".into()),
            ..Default::default()
        };
        assert_eq!(
            evaluate_capture_policy(&probe, &cfg),
            CaptureDecision::Ignore {
                reason: "excluded_app_id"
            }
        );
    }
}
