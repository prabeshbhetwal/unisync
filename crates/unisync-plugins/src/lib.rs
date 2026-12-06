//! External stdin/stdout script plugin host for UniSync.
//!
//! Security model:
//! - Plugins are folder-based (`<plugins_dir>/<plugin_id>/manifest.json`).
//! - Every plugin is **disabled by default** and requires explicit user approval.
//! - If `manifest.version` changes on disk, approval is automatically invalidated
//!   until the user re-confirms (`VersionChangedRequiresReapproval`).
//! - Executables are spawned directly via `argv` (never through `sh -c` or `cmd /C`).
//! - Hard timeout enforcement (default 30 s) kills hung processes automatically.
//! - `OpenUrl` actions are restricted strictly to `http://` and `https://` schemes.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use thiserror::Error;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use unisync_protocol::PasteRecord;

pub const DEFAULT_PLUGIN_TIMEOUT_SECS: u64 = 30;
pub const MAX_PLUGIN_TIMEOUT_SECS: u64 = 30;
pub const MAX_PLUGIN_STDOUT_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum PluginError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON parse error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("plugin not found: {0}")]
    NotFound(String),
    #[error("invalid manifest: {0}")]
    InvalidManifest(String),
    #[error("plugin '{0}' is not approved — explicit user confirmation required")]
    NotApproved(String),
    #[error("plugin '{id}' updated from v{approved} to v{current} — re-approval required")]
    VersionChangedRequiresReapproval {
        id: String,
        approved: String,
        current: String,
    },
    #[error("plugin '{0}' timed out after {1}s and was terminated")]
    TimedOut(String, u64),
    #[error("plugin '{id}' exited with status {code:?}: {stderr}")]
    ProcessFailed {
        id: String,
        code: Option<i32>,
        stderr: String,
    },
    #[error("plugin output rejected: {0}")]
    UnsafeOutput(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    /// Relative script/binary inside the plugin folder, or program name on PATH (e.g. `python3`, `node`).
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub supported_types: Vec<String>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct DiscoveredPlugin {
    pub manifest: PluginManifest,
    pub dir: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginInput {
    pub item_id: String,
    pub primary_type: String,
    pub text: Option<String>,
    pub html: Option<String>,
    pub tags: Vec<String>,
    pub source_app: Option<String>,
    pub is_code_snippet: bool,
    pub code_language: Option<String>,
}

impl PluginInput {
    pub fn from_record(rec: &PasteRecord) -> Self {
        let html = rec
            .representations
            .iter()
            .find(|r| r.rep_type == unisync_protocol::PasteType::Html)
            .and_then(|r| r.inline_data.as_ref())
            .and_then(|b| std::str::from_utf8(b).ok())
            .map(|s| s.to_string());
        Self {
            item_id: rec.id.to_string(),
            primary_type: format!("{:?}", rec.primary_type),
            text: rec.plain_text_preview(),
            html,
            tags: rec.tags.clone(),
            source_app: rec.source_app_name.clone(),
            is_code_snippet: rec.is_code_snippet,
            code_language: rec.code_language.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum PluginAction {
    ReplaceClipboard {
        text: String,
        #[serde(default)]
        html: Option<String>,
    },
    NewPaste {
        text: String,
        #[serde(default)]
        html: Option<String>,
        #[serde(default)]
        tags: Vec<String>,
    },
    Notification {
        title: String,
        body: String,
    },
    OpenUrl {
        url: String,
    },
    NoOp,
}

/// Persisted map of `plugin_id -> approved_manifest_version`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ApprovalState {
    approved_versions: HashMap<String, String>,
}

pub struct PluginHost {
    plugins_dir: PathBuf,
    approvals_path: PathBuf,
}

impl PluginHost {
    pub fn new(plugins_dir: PathBuf, approvals_path: PathBuf) -> Self {
        Self {
            plugins_dir,
            approvals_path,
        }
    }

    /// Scans `plugins_dir/*/manifest.json` and validates each manifest.
    pub fn discover(&self) -> Result<Vec<DiscoveredPlugin>, PluginError> {
        let mut out = Vec::new();
        if !self.plugins_dir.exists() {
            return Ok(out);
        }
        for entry in std::fs::read_dir(&self.plugins_dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let manifest_path = path.join("manifest.json");
            if !manifest_path.is_file() {
                continue;
            }
            let raw = std::fs::read_to_string(&manifest_path)?;
            let manifest: PluginManifest = serde_json::from_str(&raw)?;
            validate_manifest(&manifest)?;
            out.push(DiscoveredPlugin {
                manifest,
                dir: path,
            });
        }
        out.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
        Ok(out)
    }

    fn load_approvals(&self) -> ApprovalState {
        std::fs::read_to_string(&self.approvals_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn save_approvals(&self, state: &ApprovalState) -> Result<(), PluginError> {
        if let Some(parent) = self.approvals_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(state)?;
        std::fs::write(&self.approvals_path, json)?;
        Ok(())
    }

    /// Explicitly approves a plugin at its current manifest version.
    pub fn approve(&self, plugin_id: &str, version: &str) -> Result<(), PluginError> {
        let mut state = self.load_approvals();
        state
            .approved_versions
            .insert(plugin_id.to_string(), version.to_string());
        self.save_approvals(&state)
    }

    /// Revokes approval for a plugin so it cannot execute until re-enabled.
    pub fn revoke(&self, plugin_id: &str) -> Result<(), PluginError> {
        let mut state = self.load_approvals();
        state.approved_versions.remove(plugin_id);
        self.save_approvals(&state)
    }

    pub fn check_approval(&self, manifest: &PluginManifest) -> Result<(), PluginError> {
        let state = self.load_approvals();
        match state.approved_versions.get(&manifest.id) {
            None => Err(PluginError::NotApproved(manifest.id.clone())),
            Some(v) if v != &manifest.version => Err(PluginError::VersionChangedRequiresReapproval {
                id: manifest.id.clone(),
                approved: v.clone(),
                current: manifest.version.clone(),
            }),
            Some(_) => Ok(()),
        }
    }

    /// Executes an approved plugin on `input` with direct `argv` spawning and hard timeout kill.
    pub async fn run_plugin(
        &self,
        plugin_id: &str,
        input: &PluginInput,
    ) -> Result<PluginAction, PluginError> {
        let plugins = self.discover()?;
        let plugin = plugins
            .into_iter()
            .find(|p| p.manifest.id == plugin_id)
            .ok_or_else(|| PluginError::NotFound(plugin_id.to_string()))?;

        self.check_approval(&plugin.manifest)?;

        let timeout_secs = plugin
            .manifest
            .timeout_secs
            .unwrap_or(DEFAULT_PLUGIN_TIMEOUT_SECS)
            .clamp(1, MAX_PLUGIN_TIMEOUT_SECS);

        // Resolve relative command inside plugin dir without escaping
        let cmd_path = if plugin.manifest.command.starts_with("./")
            || plugin.manifest.command.starts_with(".\\")
        {
            plugin.dir.join(&plugin.manifest.command[2..])
        } else {
            PathBuf::from(&plugin.manifest.command)
        };

        let mut cmd = Command::new(&cmd_path);
        cmd.args(&plugin.manifest.args)
            .current_dir(&plugin.dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = cmd.spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            let payload = serde_json::to_vec(input)?;
            stdin.write_all(&payload).await?;
            stdin.shutdown().await?;
        }

        let output = match tokio::time::timeout(
            Duration::from_secs(timeout_secs),
            child.wait_with_output(),
        )
        .await
        {
            Ok(res) => res?,
            Err(_) => {
                // `kill_on_drop(true)` terminates the child when `wait_with_output` future drops!
                return Err(PluginError::TimedOut(plugin.manifest.id, timeout_secs));
            }
        };

        if !output.status.success() {
            return Err(PluginError::ProcessFailed {
                id: plugin.manifest.id,
                code: output.status.code(),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }
        if output.stdout.len() > MAX_PLUGIN_STDOUT_BYTES {
            return Err(PluginError::UnsafeOutput(
                "plugin stdout exceeded 2 MiB limit".into(),
            ));
        }

        let action: PluginAction = serde_json::from_slice(&output.stdout)?;
        validate_action(&action)?;
        Ok(action)
    }
}

fn validate_manifest(m: &PluginManifest) -> Result<(), PluginError> {
    if m.id.is_empty()
        || !m
            .id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(PluginError::InvalidManifest(format!(
            "plugin id '{}' must be ASCII alphanumeric/-/_",
            m.id
        )));
    }
    if m.version.trim().is_empty() || m.command.trim().is_empty() {
        return Err(PluginError::InvalidManifest(
            "version and command must not be empty".into(),
        ));
    }
    if Path::new(&m.command).components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err(PluginError::InvalidManifest(
            "command must not traverse parent directories".into(),
        ));
    }
    Ok(())
}

fn validate_action(action: &PluginAction) -> Result<(), PluginError> {
    if let PluginAction::OpenUrl { url } = action {
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(PluginError::UnsafeOutput(
                "openUrl action only allows http:// or https:// URLs".into(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn approval_gate_version_bump_and_node_execution() {
        let dir = tempdir().unwrap();
        let plugins_dir = dir.path().join("plugins");
        let pdir = plugins_dir.join("uppercase");
        std::fs::create_dir_all(&pdir).unwrap();

        // Cross-platform Node.js script that reads stdin JSON and uppercases text
        let script = r#"
const fs = require('fs');
const input = JSON.parse(fs.readFileSync(0, 'utf8'));
const out = { action: 'replaceClipboard', text: (input.text || '').toUpperCase() };
process.stdout.write(JSON.stringify(out));
"#;
        std::fs::write(pdir.join("run.js"), script).unwrap();

        let manifest_v1 = PluginManifest {
            id: "uppercase".into(),
            name: "Uppercase Text".into(),
            version: "1.0.0".into(),
            description: "Converts clipboard text to uppercase".into(),
            command: "node".into(),
            args: vec!["run.js".into()],
            supported_types: vec!["Text".into()],
            timeout_secs: Some(10),
        };
        std::fs::write(
            pdir.join("manifest.json"),
            serde_json::to_string_pretty(&manifest_v1).unwrap(),
        )
        .unwrap();

        let host = PluginHost::new(plugins_dir.clone(), dir.path().join("approvals.json"));
        let input = PluginInput {
            item_id: "0194".into(),
            primary_type: "Text".into(),
            text: Some("hello unisync".into()),
            html: None,
            tags: vec![],
            source_app: None,
            is_code_snippet: false,
            code_language: None,
        };

        // 1. Unapproved plugin is refused
        let err = host.run_plugin("uppercase", &input).await.unwrap_err();
        assert!(matches!(err, PluginError::NotApproved(_)));

        // 2. Approve v1.0.0 -> executes cleanly!
        host.approve("uppercase", "1.0.0").unwrap();
        let action = host.run_plugin("uppercase", &input).await.unwrap();
        assert_eq!(
            action,
            PluginAction::ReplaceClipboard {
                text: "HELLO UNISYNC".into(),
                html: None
            }
        );

        // 3. Bump manifest to v1.0.1 -> requires explicit re-approval!
        let mut manifest_v2 = manifest_v1;
        manifest_v2.version = "1.0.1".into();
        std::fs::write(
            pdir.join("manifest.json"),
            serde_json::to_string_pretty(&manifest_v2).unwrap(),
        )
        .unwrap();
        let err = host.run_plugin("uppercase", &input).await.unwrap_err();
        assert!(matches!(
            err,
            PluginError::VersionChangedRequiresReapproval { .. }
        ));
    }

    #[tokio::test]
    async fn hanging_plugin_is_killed_on_timeout() {
        let dir = tempdir().unwrap();
        let plugins_dir = dir.path().join("plugins");
        let pdir = plugins_dir.join("hang");
        std::fs::create_dir_all(&pdir).unwrap();
        std::fs::write(pdir.join("hang.js"), "setTimeout(() => {}, 60000);").unwrap();
        let manifest = PluginManifest {
            id: "hang".into(),
            name: "Hang Test".into(),
            version: "1.0.0".into(),
            description: String::new(),
            command: "node".into(),
            args: vec!["hang.js".into()],
            supported_types: vec![],
            timeout_secs: Some(1),
        };
        std::fs::write(
            pdir.join("manifest.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();

        let host = PluginHost::new(plugins_dir, dir.path().join("approvals.json"));
        host.approve("hang", "1.0.0").unwrap();
        let input = PluginInput {
            item_id: "1".into(),
            primary_type: "Text".into(),
            text: Some("hi".into()),
            html: None,
            tags: vec![],
            source_app: None,
            is_code_snippet: false,
            code_language: None,
        };
        let err = host.run_plugin("hang", &input).await.unwrap_err();
        assert!(matches!(err, PluginError::TimedOut(_, 1)));
    }
}
