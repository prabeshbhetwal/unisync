use crate::PlatformError;
use std::fs;
use std::path::{Path, PathBuf};

pub const LAUNCH_AGENT_LABEL: &str = "com.unisync.desktop";
const LAUNCH_AGENT_FILENAME: &str = "com.unisync.desktop.plist";

/// Returns `~/Library/LaunchAgents/com.unisync.desktop.plist`.
pub fn launch_agent_plist_path() -> Result<PathBuf, PlatformError> {
    let home = std::env::var_os("HOME").ok_or_else(|| {
        PlatformError::Autostart("HOME environment variable is not set".into())
    })?;
    Ok(PathBuf::from(home)
        .join("Library")
        .join("LaunchAgents")
        .join(LAUNCH_AGENT_FILENAME))
}

/// Checks whether the UniSync LaunchAgent plist is currently installed.
pub fn is_autostart_enabled() -> bool {
    launch_agent_plist_path()
        .map(|p| p.exists())
        .unwrap_or(false)
}

/// Enables or disables login autostart by writing or removing
/// `~/Library/LaunchAgents/com.unisync.desktop.plist`.
pub fn set_autostart(enabled: bool, app_path: &Path) -> Result<(), PlatformError> {
    let plist_path = launch_agent_plist_path()?;
    let agents_dir = plist_path.parent().ok_or_else(|| {
        PlatformError::Autostart("invalid LaunchAgents directory path".into())
    })?;
    set_autostart_in_dir(agents_dir, enabled, app_path)
}

/// Testable variant that writes or removes `com.unisync.desktop.plist` inside `agents_dir`.
pub fn set_autostart_in_dir(
    agents_dir: &Path,
    enabled: bool,
    app_path: &Path,
) -> Result<(), PlatformError> {
    let plist_path = agents_dir.join(LAUNCH_AGENT_FILENAME);
    if !enabled {
        if plist_path.exists() {
            fs::remove_file(&plist_path)?;
        }
        return Ok(());
    }

    let app_str = app_path.to_string_lossy();
    if app_str.trim().is_empty() {
        return Err(PlatformError::InvalidArgument(
            "app_path must not be empty when enabling autostart".into(),
        ));
    }

    fs::create_dir_all(agents_dir)?;

    let program_args: Vec<String> = if let Some(bundle_path) = enclosing_app_bundle(app_path) {
        vec![
            "/usr/bin/open".to_string(),
            "-g".to_string(),
            "-a".to_string(),
            bundle_path.to_string_lossy().into_owned(),
            "--args".to_string(),
            "--minimized".to_string(),
        ]
    } else {
        vec![app_str.into_owned(), "--minimized".to_string()]
    };

    let args_xml: String = program_args
        .iter()
        .map(|arg| format!("        <string>{}</string>\n", xml_escape(arg)))
        .collect();

    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LAUNCH_AGENT_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
{args_xml}    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <false/>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
"#
    );

    let tmp_path = agents_dir.join(format!("{LAUNCH_AGENT_FILENAME}.tmp"));
    fs::write(&tmp_path, plist.as_bytes())?;
    fs::rename(&tmp_path, &plist_path)?;
    Ok(())
}

fn enclosing_app_bundle(app_path: &Path) -> Option<&Path> {
    for ancestor in app_path.ancestors() {
        let is_app_ext = ancestor
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"));
        if is_app_ext && !ancestor.is_file() {
            return Some(ancestor);
        }
    }
    None
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}
