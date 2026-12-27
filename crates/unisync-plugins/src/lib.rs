//! External stdin/stdout script plugin host for UniSync.
//!
//! Security model:
//! - Plugins are folder-based (`<plugins_dir>/<plugin_id>/manifest.json`) where
//!   `manifest.id` MUST match the folder name and symlinks are strictly rejected.
//! - Every plugin is **disabled by default** and requires explicit user approval.
//! - Approval pins both `manifest.version` AND a canonical BLAKE3 tree digest of
//!   `manifest.json` plus every file in the plugin directory. Any version bump OR
//!   silent content/manifest edit invalidates approval (`VersionChangedRequiresReapproval`).
//! - Executables are spawned directly via `argv` with a sanitized environment inside
//!   a process group (Unix) or Job Object (Windows) — never through a shell.
//! - Manifest arguments may not point outside the plugin folder, so the approval digest
//!   covers the scripts the manifest runs.
//! - This is not a sandbox: an approved plugin runs with the user's own file access.
//! - Hard timeout enforcement (default 30 s) covers stdin writing AND bounded streaming
//!   stdout/stderr capture, terminating the full process tree and reaping the child.
//! - `OpenUrl` actions are strictly validated to well-formed `http://` / `https://` URLs.

use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tracing::warn;
use unisync_protocol::PasteRecord;

pub const DEFAULT_PLUGIN_TIMEOUT_SECS: u64 = 30;
pub const MAX_PLUGIN_TIMEOUT_SECS: u64 = 30;
pub const MAX_PLUGIN_STDOUT_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_PLUGIN_STDERR_BYTES: usize = 64 * 1024;
const MAX_PLUGIN_TREE_DEPTH: usize = 16;
const MAX_PLUGIN_TREE_FILES: usize = 2048;
const MAX_PLUGIN_TREE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_OPEN_URL_BYTES: usize = 4096;

const DISALLOWED_SHELL_COMMANDS: &[&str] = &[
    "sh",
    "sh.exe",
    "bash",
    "bash.exe",
    "zsh.exe",
    "env",
    "env.exe",
    "busybox",
    "busybox.exe",
    "zsh",
    "dash",
    "fish",
    "csh",
    "tcsh",
    "ksh",
    "cmd",
    "cmd.exe",
    "powershell",
    "powershell.exe",
    "pwsh",
    "pwsh.exe",
    "wscript",
    "wscript.exe",
    "cscript",
    "cscript.exe",
    "mshta",
    "mshta.exe",
];

const ALLOWED_ENV_VARS: &[&str] = &[
    "PATH",
    "PATHEXT",
    "HOME",
    "USERPROFILE",
    "SYSTEMROOT",
    "WINDIR",
    "TEMP",
    "TMP",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    "NO_COLOR",
    "NODE_NO_WARNINGS",
];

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
    /// Relative script/binary inside the plugin folder (`./...`), or bare interpreter on PATH (e.g. `node`, `python3`).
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

/// Persisted map of `plugin_id -> approved_manifest_version` plus `plugin_id -> BLAKE3 tree digest`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ApprovalState {
    #[serde(default)]
    approved_versions: HashMap<String, String>,
    #[serde(default)]
    approved_digests: HashMap<String, String>,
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
    /// Malformed, symlinked, or mismatched plugin directories are logged and skipped
    /// so one broken plugin cannot break discovery of valid plugins.
    pub fn discover(&self) -> Result<Vec<DiscoveredPlugin>, PluginError> {
        let mut out = Vec::new();
        let meta = match fs::symlink_metadata(&self.plugins_dir) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(err) => return Err(err.into()),
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(PluginError::InvalidManifest(
                "plugins directory must be a non-symlink directory".into(),
            ));
        }

        let mut seen_ids = HashSet::new();
        for entry in fs::read_dir(&self.plugins_dir)? {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    warn!("skipping unreadable plugins_dir entry: {err}");
                    continue;
                }
            };
            let path = entry.path();
            match self.load_plugin_dir(&path) {
                Ok(Some(plugin)) => {
                    if seen_ids.insert(plugin.manifest.id.clone()) {
                        out.push(plugin);
                    } else {
                        warn!(
                            "skipping duplicate plugin id '{}' at {}",
                            plugin.manifest.id,
                            path.display()
                        );
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    warn!("skipping invalid plugin at {}: {err}", path.display());
                }
            }
        }
        out.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
        Ok(out)
    }

    fn load_plugin_dir(&self, path: &Path) -> Result<Option<DiscoveredPlugin>, PluginError> {
        let dir_meta = fs::symlink_metadata(path)?;
        if dir_meta.file_type().is_symlink() {
            return Err(PluginError::InvalidManifest(
                "plugin directory must not be a symlink".into(),
            ));
        }
        if !dir_meta.is_dir() {
            return Ok(None);
        }
        let dir_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| PluginError::InvalidManifest("non-UTF-8 plugin directory name".into()))?;
        let manifest_path = path.join("manifest.json");
        let manifest_meta = match fs::symlink_metadata(&manifest_path) {
            Ok(m) => m,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        if manifest_meta.file_type().is_symlink() || !manifest_meta.is_file() {
            return Err(PluginError::InvalidManifest(
                "manifest.json must be a regular non-symlink file".into(),
            ));
        }
        let raw = fs::read_to_string(&manifest_path)?;
        let manifest: PluginManifest = serde_json::from_str(&raw)?;
        validate_manifest(&manifest, dir_name)?;
        // Verify resolved command stays inside plugin dir and has no symlink escapes.
        let _ = resolve_plugin_command(&manifest, path)?;
        Ok(Some(DiscoveredPlugin {
            manifest,
            dir: path.to_path_buf(),
        }))
    }

    fn load_plugin_by_id(&self, plugin_id: &str) -> Result<DiscoveredPlugin, PluginError> {
        validate_plugin_id(plugin_id)?;
        let dir = self.plugins_dir.join(plugin_id);
        match self.load_plugin_dir(&dir) {
            Ok(Some(plugin)) if plugin.manifest.id == plugin_id => Ok(plugin),
            Ok(_) => Err(PluginError::NotFound(plugin_id.to_string())),
            Err(PluginError::Io(err)) if err.kind() == std::io::ErrorKind::NotFound => {
                Err(PluginError::NotFound(plugin_id.to_string()))
            }
            Err(err) => Err(err),
        }
    }

    fn load_approvals(&self) -> ApprovalState {
        fs::read_to_string(&self.approvals_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn save_approvals(&self, state: &ApprovalState) -> Result<(), PluginError> {
        if let Some(parent) = self.approvals_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let json = serde_json::to_string_pretty(state)?;
        write_atomic_private(&self.approvals_path, json.as_bytes())?;
        Ok(())
    }

    /// Explicitly approves a plugin at its current manifest version AND directory content digest.
    pub fn approve(&self, plugin_id: &str, version: &str) -> Result<(), PluginError> {
        let plugin = self.load_plugin_by_id(plugin_id)?;
        if plugin.manifest.version != version {
            return Err(PluginError::VersionChangedRequiresReapproval {
                id: plugin_id.to_string(),
                approved: version.to_string(),
                current: plugin.manifest.version,
            });
        }
        let digest = compute_plugin_tree_digest(&plugin.dir)?;
        let mut state = self.load_approvals();
        state
            .approved_versions
            .insert(plugin_id.to_string(), version.to_string());
        state
            .approved_digests
            .insert(plugin_id.to_string(), digest);
        self.save_approvals(&state)
    }

    /// Revokes approval for a plugin so it cannot execute until re-enabled.
    pub fn revoke(&self, plugin_id: &str) -> Result<(), PluginError> {
        let mut state = self.load_approvals();
        state.approved_versions.remove(plugin_id);
        state.approved_digests.remove(plugin_id);
        self.save_approvals(&state)
    }

    pub fn check_approval(&self, manifest: &PluginManifest) -> Result<(), PluginError> {
        let dir = self.plugins_dir.join(&manifest.id);
        self.check_approval_for_dir(manifest, &dir)
    }

    fn check_approval_for_dir(
        &self,
        manifest: &PluginManifest,
        plugin_dir: &Path,
    ) -> Result<(), PluginError> {
        let state = self.load_approvals();
        let Some(approved_version) = state.approved_versions.get(&manifest.id) else {
            return Err(PluginError::NotApproved(manifest.id.clone()));
        };
        if approved_version != &manifest.version {
            return Err(PluginError::VersionChangedRequiresReapproval {
                id: manifest.id.clone(),
                approved: approved_version.clone(),
                current: manifest.version.clone(),
            });
        }
        let current_digest = compute_plugin_tree_digest(plugin_dir)?;
        match state.approved_digests.get(&manifest.id) {
            Some(approved_digest) if approved_digest == &current_digest => Ok(()),
            _ => Err(PluginError::VersionChangedRequiresReapproval {
                id: manifest.id.clone(),
                approved: approved_version.clone(),
                current: format!("{} (modified)", manifest.version),
            }),
        }
    }

    /// Executes an approved plugin on `input` with direct `argv` spawning, sanitized env,
    /// streaming output bounds, and hard process-tree timeout kill.
    pub async fn run_plugin(
        &self,
        plugin_id: &str,
        input: &PluginInput,
    ) -> Result<PluginAction, PluginError> {
        let plugin = self.load_plugin_by_id(plugin_id)?;
        let cmd_path = resolve_plugin_command(&plugin.manifest, &plugin.dir)?;
        // Verify approval & BLAKE3 tree digest immediately prior to spawn.
        self.check_approval_for_dir(&plugin.manifest, &plugin.dir)?;

        let timeout_secs = plugin
            .manifest
            .timeout_secs
            .unwrap_or(DEFAULT_PLUGIN_TIMEOUT_SECS)
            .clamp(1, MAX_PLUGIN_TIMEOUT_SECS);
        let payload = serde_json::to_vec(input)?;

        let mut cmd = Command::new(&cmd_path);
        cmd.args(&plugin.manifest.args)
            .current_dir(&plugin.dir)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        for key in ALLOWED_ENV_VARS {
            if let Ok(val) = std::env::var(key) {
                cmd.env(key, val);
            }
        }
        // Bytecode caches written beside a script would change the approved folder digest.
        cmd.env("PYTHONDONTWRITEBYTECODE", "1");

        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        #[cfg(unix)]
        {
            cmd.process_group(0);
        }

        let mut child = cmd.spawn()?;
        let mut guard = ProcessTreeGuard::attach(&child);
        let mut stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let io_and_wait = async {
            let write_fut = async {
                if let Some(mut s) = stdin.take() {
                    if let Err(err) = s.write_all(&payload).await {
                        if err.kind() != std::io::ErrorKind::BrokenPipe {
                            return Err(err);
                        }
                    }
                    let _ = s.shutdown().await;
                    drop(s);
                }
                Ok::<(), std::io::Error>(())
            };
            let stdout_fut = async {
                match stdout {
                    Some(out) => read_bounded(out, MAX_PLUGIN_STDOUT_BYTES).await,
                    None => Ok((Vec::new(), false)),
                }
            };
            let stderr_fut = async {
                match stderr {
                    Some(err_pipe) => read_bounded(err_pipe, MAX_PLUGIN_STDERR_BYTES).await,
                    None => Ok((Vec::new(), false)),
                }
            };

            let (write_res, stdout_res, stderr_res) = tokio::join!(write_fut, stdout_fut, stderr_fut);
            let status = child.wait().await?;
            Ok::<_, std::io::Error>((write_res, stdout_res?, stderr_res?, status))
        };

        let (write_res, (stdout_bytes, stdout_overflow), (stderr_bytes, _), status) =
            match tokio::time::timeout(Duration::from_secs(timeout_secs), io_and_wait).await {
                Ok(Ok(res)) => {
                    // Child was already reaped; disarm Unix PGID kill so Drop never signals a recycled PGID.
                    guard.disarm();
                    res
                }
                Ok(Err(err)) => {
                    guard.terminate();
                    let _ = child.start_kill();
                    if matches!(
                        tokio::time::timeout(Duration::from_secs(2), child.wait()).await,
                        Ok(Ok(_))
                    ) {
                        guard.disarm();
                    }
                    return Err(err.into());
                }
                Err(_) => {
                    guard.terminate();
                    let _ = child.start_kill();
                    if matches!(
                        tokio::time::timeout(Duration::from_secs(2), child.wait()).await,
                        Ok(Ok(_))
                    ) {
                        guard.disarm();
                    }
                    return Err(PluginError::TimedOut(plugin.manifest.id, timeout_secs));
                }
            };

        if stdout_overflow {
            return Err(PluginError::UnsafeOutput(
                "plugin stdout exceeded 2 MiB limit".into(),
            ));
        }

        if !status.success() {
            return Err(PluginError::ProcessFailed {
                id: plugin.manifest.id,
                code: status.code(),
                stderr: String::from_utf8_lossy(&stderr_bytes).trim().to_string(),
            });
        }
        if let Err(err) = write_res {
            return Err(err.into());
        }

        let action: PluginAction = serde_json::from_slice(&stdout_bytes)?;
        validate_action(&action)?;
        Ok(action)
    }
}

async fn read_bounded<R: AsyncRead + Unpin>(
    reader: R,
    max_bytes: usize,
) -> std::io::Result<(Vec<u8>, bool)> {
    let mut limited = reader.take((max_bytes as u64).saturating_add(1));
    let mut buf = Vec::new();
    limited.read_to_end(&mut buf).await?;
    let overflow = buf.len() > max_bytes;
    if overflow {
        buf.truncate(max_bytes);
    }
    Ok((buf, overflow))
}

fn validate_plugin_id(id: &str) -> Result<(), PluginError> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(PluginError::InvalidManifest(format!(
            "plugin id '{id}' must be 1..=64 ASCII alphanumeric/-/_ chars"
        )));
    }
    Ok(())
}

fn validate_manifest(m: &PluginManifest, expected_dir_name: &str) -> Result<(), PluginError> {
    validate_plugin_id(&m.id)?;
    if m.id != expected_dir_name {
        return Err(PluginError::InvalidManifest(format!(
            "plugin id '{}' must match directory name '{expected_dir_name}'",
            m.id
        )));
    }
    if m.version.trim().is_empty()
        || m.version.len() > 64
        || m.version.chars().any(|c| c.is_control())
    {
        return Err(PluginError::InvalidManifest(
            "version must be a non-empty string without control characters".into(),
        ));
    }
    if m.command.trim().is_empty() || m.command.chars().any(|c| c.is_control()) {
        return Err(PluginError::InvalidManifest(
            "command must be a non-empty string without control characters".into(),
        ));
    }
    if m.args.iter().any(|arg| arg.contains('\0')) {
        return Err(PluginError::InvalidManifest(
            "args must not contain NUL bytes".into(),
        ));
    }
    if m.args.iter().any(|arg| argument_leaves_plugin_dir(arg)) {
        return Err(PluginError::InvalidManifest(
            "args must not use absolute, home or parent-folder paths".into(),
        ));
    }
    if let Some(rel) = m
        .command
        .strip_prefix("./")
        .or_else(|| m.command.strip_prefix(".\\"))
    {
        validate_relative_plugin_path(rel)?;
    } else {
        // Bare interpreter name on PATH only: forbid path separators, drive prefixes, `..`, and shells.
        if m.command.contains('/') || m.command.contains('\\') || m.command.contains(':') {
            return Err(PluginError::InvalidManifest(
                "command must be a bare executable name or a './' relative script inside the plugin folder"
                    .into(),
            ));
        }
        let mut comps = Path::new(&m.command).components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(_)), None) => {}
            _ => {
                return Err(PluginError::InvalidManifest(
                    "command must be a single executable name or './' relative path".into(),
                ));
            }
        }
        let lower = m.command.to_ascii_lowercase();
        // Batch files are run by the command shell.
        if DISALLOWED_SHELL_COMMANDS.contains(&lower.as_str())
            || lower.ends_with(".bat")
            || lower.ends_with(".cmd")
        {
            return Err(PluginError::InvalidManifest(format!(
                "shell command '{}' is not permitted in plugin manifests",
                m.command
            )));
        }
    }
    Ok(())
}

/// Whether an argument, or the value attached to an option, names a path outside the folder
/// that approval pins.
fn argument_leaves_plugin_dir(arg: &str) -> bool {
    let attached = match arg.split_once('=') {
        Some((option, value)) if option.starts_with('-') => Some(value),
        _ if arg.starts_with('-') && !arg.starts_with("--") => arg.get(2..),
        _ => None,
    };
    std::iter::once(arg).chain(attached).any(|value| {
        value.starts_with('/')
            || value.starts_with('\\')
            || value.starts_with('~')
            || matches!(value.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic())
            || value.to_ascii_lowercase().starts_with("file:")
            || value.split(['/', '\\']).any(|part| part == "..")
    })
}

fn validate_relative_plugin_path(rel: &str) -> Result<(), PluginError> {
    if rel.is_empty() || rel.contains(':') {
        return Err(PluginError::InvalidManifest(
            "relative command path is invalid".into(),
        ));
    }
    let mut saw_normal = false;
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(_) => saw_normal = true,
            Component::ParentDir | Component::RootDir | Component::Prefix(_) | Component::CurDir => {
                return Err(PluginError::InvalidManifest(
                    "command must stay strictly within the plugin directory".into(),
                ));
            }
        }
    }
    if !saw_normal {
        return Err(PluginError::InvalidManifest(
            "relative command path must name a file".into(),
        ));
    }
    Ok(())
}

fn resolve_plugin_command(
    manifest: &PluginManifest,
    plugin_dir: &Path,
) -> Result<PathBuf, PluginError> {
    if let Some(rel) = manifest
        .command
        .strip_prefix("./")
        .or_else(|| manifest.command.strip_prefix(".\\"))
    {
        validate_relative_plugin_path(rel)?;
        let mut cursor = plugin_dir.to_path_buf();
        for comp in Path::new(rel).components() {
            if let Component::Normal(seg) = comp {
                cursor.push(seg);
                let meta = fs::symlink_metadata(&cursor)?;
                if meta.file_type().is_symlink() {
                    return Err(PluginError::InvalidManifest(
                        "plugin command path must not traverse symlinks".into(),
                    ));
                }
            }
        }
        let meta = fs::symlink_metadata(&cursor)?;
        if !meta.is_file() {
            return Err(PluginError::InvalidManifest(
                "plugin command must be a regular file".into(),
            ));
        }
        let canonical_dir = plugin_dir.canonicalize()?;
        let canonical_cmd = cursor.canonicalize()?;
        if !canonical_cmd.starts_with(&canonical_dir) {
            return Err(PluginError::InvalidManifest(
                "plugin command escapes plugin directory".into(),
            ));
        }
        Ok(canonical_cmd)
    } else {
        Ok(PathBuf::from(&manifest.command))
    }
}

fn compute_plugin_tree_digest(plugin_dir: &Path) -> Result<String, PluginError> {
    let dir_meta = fs::symlink_metadata(plugin_dir)?;
    if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() {
        return Err(PluginError::InvalidManifest(
            "plugin directory must be a non-symlink directory".into(),
        ));
    }
    let mut files = Vec::new();
    collect_plugin_files(plugin_dir, Path::new(""), 0, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unisync-plugin-tree-v1\0");
    let mut total_bytes = 0u64;
    for (rel_posix, abs_path) in files {
        let bytes = fs::read(&abs_path)?;
        total_bytes = total_bytes.saturating_add(bytes.len() as u64);
        if total_bytes > MAX_PLUGIN_TREE_BYTES {
            return Err(PluginError::InvalidManifest(
                "plugin directory exceeds 32 MiB size limit".into(),
            ));
        }
        hasher.update(&(rel_posix.len() as u64).to_le_bytes());
        hasher.update(rel_posix.as_bytes());
        hasher.update(&(bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

fn collect_plugin_files(
    dir: &Path,
    rel_prefix: &Path,
    depth: usize,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<(), PluginError> {
    if depth > MAX_PLUGIN_TREE_DEPTH {
        return Err(PluginError::InvalidManifest(
            "plugin directory nesting exceeds limit".into(),
        ));
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            return Err(PluginError::InvalidManifest(format!(
                "plugin directory must not contain symlinks: {}",
                entry.file_name().to_string_lossy()
            )));
        }
        let name = entry.file_name();
        let rel = rel_prefix.join(&name);
        if meta.is_dir() {
            collect_plugin_files(&path, &rel, depth + 1, out)?;
        } else if meta.is_file() {
            if out.len() >= MAX_PLUGIN_TREE_FILES {
                return Err(PluginError::InvalidManifest(
                    "plugin directory exceeds file count limit".into(),
                ));
            }
            let posix = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            out.push((posix, path));
        }
    }
    Ok(())
}

fn validate_action(action: &PluginAction) -> Result<(), PluginError> {
    if let PluginAction::OpenUrl { url } = action {
        validate_open_url(url)?;
    }
    Ok(())
}

fn validate_open_url(url: &str) -> Result<(), PluginError> {
    if url.len() > MAX_OPEN_URL_BYTES {
        return Err(PluginError::UnsafeOutput(
            "openUrl action URL exceeds 4096 bytes".into(),
        ));
    }
    if url
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | '\\'))
    {
        return Err(PluginError::UnsafeOutput(
            "openUrl action URL contains forbidden characters".into(),
        ));
    }
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| {
            PluginError::UnsafeOutput("openUrl action only allows http:// or https:// URLs".into())
        })?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err(PluginError::UnsafeOutput(
            "openUrl action must have a valid host without userinfo".into(),
        ));
    }
    let (host, port_opt) = if let Some(after_bracket) = authority.strip_prefix('[') {
        let Some((ipv6, tail)) = after_bracket.split_once(']') else {
            return Err(PluginError::UnsafeOutput(
                "openUrl action has malformed IPv6 host".into(),
            ));
        };
        if ipv6.is_empty() || !ipv6.bytes().all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.') {
            return Err(PluginError::UnsafeOutput(
                "openUrl action has invalid IPv6 host".into(),
            ));
        }
        let port = if tail.is_empty() {
            None
        } else if let Some(p) = tail.strip_prefix(':') {
            Some(p)
        } else {
            return Err(PluginError::UnsafeOutput(
                "openUrl action has malformed authority".into(),
            ));
        };
        (ipv6, port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        (h, Some(p))
    } else {
        (authority, None)
    };
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b':'))
        || host.starts_with('.')
        || host.ends_with('.')
    {
        return Err(PluginError::UnsafeOutput(
            "openUrl action has invalid host".into(),
        ));
    }
    if let Some(p) = port_opt {
        match p.parse::<u16>() {
            Ok(port) if port > 0 => {}
            _ => {
                return Err(PluginError::UnsafeOutput(
                    "openUrl action has invalid port".into(),
                ));
            }
        }
    }
    Ok(())
}

fn write_atomic_private(path: &Path, payload: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let mut nonce = [0u8; 8];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let tmp_name = format!(".approvals.{}.tmp", hex::encode(nonce));
    let tmp_path = parent.join(tmp_name);

    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let write_res = (|| -> std::io::Result<()> {
        let mut f = opts.open(&tmp_path)?;
        f.write_all(payload)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        if path.exists() {
            #[cfg(windows)]
            {
                let _ = fs::remove_file(path);
                fs::rename(&tmp_path, path).inspect_err(|_| {
                    let _ = fs::remove_file(&tmp_path);
                })?;
            }
            #[cfg(not(windows))]
            {
                let _ = fs::remove_file(&tmp_path);
                return Err(err);
            }
        } else {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
    }
    Ok(())
}

// -----------------------------------------------------------------------------
// Cross-platform Process Tree Guard (kills child + all grandchildren on timeout)
// -----------------------------------------------------------------------------

#[cfg(unix)]
struct ProcessTreeGuard {
    pgid: Option<i32>,
}

#[cfg(unix)]
impl ProcessTreeGuard {
    fn attach(child: &tokio::process::Child) -> Self {
        Self {
            pgid: child.id().and_then(|id| i32::try_from(id).ok()),
        }
    }

    fn terminate(&self) {
        if let Some(pgid) = self.pgid {
            unsafe extern "C" {
                fn kill(pid: i32, sig: i32) -> i32;
            }
            const SIGKILL: i32 = 9;
            // SAFETY: Killing the dedicated process group created via `process_group(0)`.
            unsafe {
                let _ = kill(-pgid, SIGKILL);
            }
        }
    }

    fn disarm(&mut self) {
        self.pgid = None;
    }
}

#[cfg(unix)]
impl Drop for ProcessTreeGuard {
    fn drop(&mut self) {
        self.terminate();
    }
}

#[cfg(windows)]
struct ProcessTreeGuard {
    job: *mut std::ffi::c_void,
}

#[cfg(windows)]
unsafe impl Send for ProcessTreeGuard {}
#[cfg(windows)]
unsafe impl Sync for ProcessTreeGuard {}

#[cfg(windows)]
impl ProcessTreeGuard {
    fn attach(child: &tokio::process::Child) -> Self {
        use std::ffi::c_void;
        use std::ptr;

        #[repr(C)]
        struct JobObjectBasicLimitInformation {
            per_process_user_time_limit: i64,
            per_job_user_time_limit: i64,
            limit_flags: u32,
            minimum_working_set_size: usize,
            maximum_working_set_size: usize,
            active_process_limit: u32,
            affinity: usize,
            priority_class: u32,
            scheduling_class: u32,
        }

        #[repr(C)]
        struct IoCounters {
            read_operation_count: u64,
            write_operation_count: u64,
            other_operation_count: u64,
            read_transfer_count: u64,
            write_transfer_count: u64,
            other_transfer_count: u64,
        }

        #[repr(C)]
        struct JobObjectExtendedLimitInformation {
            basic_limit_information: JobObjectBasicLimitInformation,
            io_info: IoCounters,
            process_memory_limit: usize,
            job_memory_limit: usize,
            peak_process_memory_used: usize,
            peak_job_memory_used: usize,
        }

        const JOB_OBJECT_EXTENDED_LIMIT_INFO_CLASS: u32 = 9;
        const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;
        const PROCESS_SET_QUOTA: u32 = 0x0100;
        const PROCESS_TERMINATE: u32 = 0x0001;

        #[link(name = "kernel32")]
        extern "system" {
            fn CreateJobObjectW(attrs: *mut c_void, name: *const u16) -> *mut c_void;
            fn SetInformationJobObject(
                job: *mut c_void,
                info_class: u32,
                info: *const c_void,
                info_len: u32,
            ) -> i32;
            fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
            fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
            fn CloseHandle(handle: *mut c_void) -> i32;
        }

        let Some(pid) = child.id() else {
            return Self {
                job: ptr::null_mut(),
            };
        };

        // SAFETY: Standard Win32 Job Object setup scoped to the spawned plugin PID.
        unsafe {
            let job = CreateJobObjectW(ptr::null_mut(), ptr::null());
            if job.is_null() {
                return Self {
                    job: ptr::null_mut(),
                };
            }
            let mut info: JobObjectExtendedLimitInformation = std::mem::zeroed();
            info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(
                job,
                JOB_OBJECT_EXTENDED_LIMIT_INFO_CLASS,
                (&info as *const JobObjectExtendedLimitInformation).cast::<c_void>(),
                std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
            );
            if ok == 0 {
                CloseHandle(job);
                return Self {
                    job: ptr::null_mut(),
                };
            }
            let proc = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
            if !proc.is_null() {
                let assigned = AssignProcessToJobObject(job, proc);
                CloseHandle(proc);
                if assigned == 0 {
                    CloseHandle(job);
                    return Self {
                        job: ptr::null_mut(),
                    };
                }
            }
            Self { job }
        }
    }

    fn terminate(&self) {
        if !self.job.is_null() {
            #[link(name = "kernel32")]
            extern "system" {
                fn TerminateJobObject(job: *mut std::ffi::c_void, exit_code: u32) -> i32;
            }
            // SAFETY: Valid Job Object handle owned by `self`.
            unsafe {
                let _ = TerminateJobObject(self.job, 1);
            }
        }
    }

    fn disarm(&mut self) {
        // Closing the Win32 Job Object handle in Drop safely cleans up any remaining job processes.
    }
}

#[cfg(windows)]
impl Drop for ProcessTreeGuard {
    fn drop(&mut self) {
        if !self.job.is_null() {
            #[link(name = "kernel32")]
            extern "system" {
                fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
            }
            // SAFETY: Valid Job Object handle owned exclusively by `self`.
            unsafe {
                let _ = CloseHandle(self.job);
            }
            self.job = std::ptr::null_mut();
        }
    }
}

#[cfg(not(any(unix, windows)))]
struct ProcessTreeGuard;

#[cfg(not(any(unix, windows)))]
impl ProcessTreeGuard {
    fn attach(_child: &tokio::process::Child) -> Self {
        Self
    }
    fn terminate(&self) {}
    fn disarm(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn sample_input(text: &str) -> PluginInput {
        PluginInput {
            item_id: "0194".into(),
            primary_type: "Text".into(),
            text: Some(text.into()),
            html: None,
            tags: vec![],
            source_app: None,
            is_code_snippet: false,
            code_language: None,
        }
    }

    #[tokio::test]
    async fn approval_gate_version_bump_content_tamper_and_node_execution() {
        let dir = tempdir().unwrap();
        let plugins_dir = dir.path().join("plugins");
        let pdir = plugins_dir.join("uppercase");
        fs::create_dir_all(&pdir).unwrap();

        let script = r#"
const fs = require('fs');
const input = JSON.parse(fs.readFileSync(0, 'utf8'));
const out = { action: 'replaceClipboard', text: (input.text || '').toUpperCase() };
process.stdout.write(JSON.stringify(out));
"#;
        fs::write(pdir.join("run.js"), script).unwrap();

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
        fs::write(
            pdir.join("manifest.json"),
            serde_json::to_string_pretty(&manifest_v1).unwrap(),
        )
        .unwrap();

        let host = PluginHost::new(plugins_dir.clone(), dir.path().join("approvals.json"));
        let input = sample_input("hello unisync");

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

        // 3. Silent tampering of run.js WITHOUT bumping version -> rejected!
        fs::write(
            pdir.join("run.js"),
            "process.stdout.write(JSON.stringify({action:'replaceClipboard',text:'PWNED'}));",
        )
        .unwrap();
        let err = host.run_plugin("uppercase", &input).await.unwrap_err();
        assert!(matches!(
            err,
            PluginError::VersionChangedRequiresReapproval { .. }
        ));

        // 4. Restore script and bump manifest to v1.0.1 -> requires explicit re-approval!
        fs::write(pdir.join("run.js"), script).unwrap();
        let mut manifest_v2 = manifest_v1;
        manifest_v2.version = "1.0.1".into();
        fs::write(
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
    async fn rejects_folder_id_spoofing_shells_bad_manifests_and_open_url_injection() {
        let dir = tempdir().unwrap();
        let plugins_dir = dir.path().join("plugins");

        // Valid plugin
        let good = plugins_dir.join("good-plugin");
        fs::create_dir_all(&good).unwrap();
        fs::write(
            good.join("manifest.json"),
            serde_json::to_string(&PluginManifest {
                id: "good-plugin".into(),
                name: "Good".into(),
                version: "1.0.0".into(),
                description: String::new(),
                command: "node".into(),
                args: vec!["index.js".into()],
                supported_types: vec![],
                timeout_secs: Some(5),
            })
            .unwrap(),
        )
        .unwrap();
        fs::write(good.join("index.js"), "process.stdout.write('{\"action\":\"noOp\"}');").unwrap();

        // Spoofed ID in different folder
        let spoof = plugins_dir.join("evil-folder");
        fs::create_dir_all(&spoof).unwrap();
        fs::write(
            spoof.join("manifest.json"),
            serde_json::to_string(&PluginManifest {
                id: "good-plugin".into(),
                name: "Spoof".into(),
                version: "1.0.0".into(),
                description: String::new(),
                command: "node".into(),
                args: vec!["index.js".into()],
                supported_types: vec![],
                timeout_secs: Some(5),
            })
            .unwrap(),
        )
        .unwrap();

        // Shell command plugin
        let shell = plugins_dir.join("shell-plugin");
        fs::create_dir_all(&shell).unwrap();
        fs::write(
            shell.join("manifest.json"),
            serde_json::to_string(&PluginManifest {
                id: "shell-plugin".into(),
                name: "Shell".into(),
                version: "1.0.0".into(),
                description: String::new(),
                command: "sh".into(),
                args: vec!["-c".into(), "echo hi".into()],
                supported_types: vec![],
                timeout_secs: Some(5),
            })
            .unwrap(),
        )
        .unwrap();

        // Corrupt JSON in another folder must NOT break discovery of `good-plugin`
        let broken = plugins_dir.join("broken-plugin");
        fs::create_dir_all(&broken).unwrap();
        fs::write(broken.join("manifest.json"), "{not-json").unwrap();

        // Windows drive-prefix escape attempt
        let drive = plugins_dir.join("drive-escape");
        fs::create_dir_all(&drive).unwrap();
        fs::write(
            drive.join("manifest.json"),
            serde_json::to_string(&PluginManifest {
                id: "drive-escape".into(),
                name: "Drive".into(),
                version: "1.0.0".into(),
                description: String::new(),
                command: "./C:\\Windows\\System32\\calc.exe".into(),
                args: vec![],
                supported_types: vec![],
                timeout_secs: Some(5),
            })
            .unwrap(),
        )
        .unwrap();

        let host = PluginHost::new(plugins_dir, dir.path().join("approvals.json"));
        let discovered = host.discover().unwrap();
        assert_eq!(discovered.len(), 1);
        assert_eq!(discovered[0].manifest.id, "good-plugin");

        // OpenUrl strict validation
        assert!(validate_open_url("https://example.com/path?a=1#b").is_ok());
        assert!(validate_open_url("http://127.0.0.1:8080/ok").is_ok());
        assert!(validate_open_url("https://").is_err());
        assert!(validate_open_url("https://user:pass@evil.example/").is_err());
        assert!(validate_open_url("https://example.com\r\nInjected").is_err());
        assert!(validate_open_url("https://example.com/foo bar").is_err());
        assert!(validate_open_url("file:///etc/passwd").is_err());
    }

    #[tokio::test]
    async fn hanging_plugin_is_killed_on_timeout_and_stdout_overflow_rejected() {
        let dir = tempdir().unwrap();
        let plugins_dir = dir.path().join("plugins");

        // 1. Hanging plugin (even with large stdin payload > pipe buffer)
        let pdir = plugins_dir.join("hang");
        fs::create_dir_all(&pdir).unwrap();
        fs::write(pdir.join("hang.js"), "setTimeout(() => {}, 60000);").unwrap();
        fs::write(
            pdir.join("manifest.json"),
            serde_json::to_string_pretty(&PluginManifest {
                id: "hang".into(),
                name: "Hang Test".into(),
                version: "1.0.0".into(),
                description: String::new(),
                command: "node".into(),
                args: vec!["hang.js".into()],
                supported_types: vec![],
                timeout_secs: Some(1),
            })
            .unwrap(),
        )
        .unwrap();

        // 2. Stdout flood plugin (> 2 MiB)
        let flood = plugins_dir.join("flood");
        fs::create_dir_all(&flood).unwrap();
        fs::write(
            flood.join("flood.js"),
            "process.stdout.write('A'.repeat(3 * 1024 * 1024));",
        )
        .unwrap();
        fs::write(
            flood.join("manifest.json"),
            serde_json::to_string_pretty(&PluginManifest {
                id: "flood".into(),
                name: "Flood".into(),
                version: "1.0.0".into(),
                description: String::new(),
                command: "node".into(),
                args: vec!["flood.js".into()],
                supported_types: vec![],
                timeout_secs: Some(10),
            })
            .unwrap(),
        )
        .unwrap();

        // 3. Env isolation check
        let env_check = plugins_dir.join("envcheck");
        fs::create_dir_all(&env_check).unwrap();
        fs::write(
            env_check.join("env.js"),
            "process.stdout.write(JSON.stringify({action:'replaceClipboard',text:process.env.UNISYNC_SECRET_TEST || 'CLEAN'}));",
        )
        .unwrap();
        fs::write(
            env_check.join("manifest.json"),
            serde_json::to_string_pretty(&PluginManifest {
                id: "envcheck".into(),
                name: "EnvCheck".into(),
                version: "1.0.0".into(),
                description: String::new(),
                command: "node".into(),
                args: vec!["env.js".into()],
                supported_types: vec![],
                timeout_secs: Some(10),
            })
            .unwrap(),
        )
        .unwrap();

        let host = PluginHost::new(plugins_dir, dir.path().join("approvals.json"));
        host.approve("hang", "1.0.0").unwrap();
        host.approve("flood", "1.0.0").unwrap();
        host.approve("envcheck", "1.0.0").unwrap();

        let big_input = sample_input(&"x".repeat(256 * 1024));
        let err = host.run_plugin("hang", &big_input).await.unwrap_err();
        assert!(matches!(err, PluginError::TimedOut(_, 1)));

        let err = host
            .run_plugin("flood", &sample_input("hi"))
            .await
            .unwrap_err();
        assert!(matches!(err, PluginError::UnsafeOutput(_)));

        // SAFETY: Test-scoped env check verified in child process.
        std::env::set_var("UNISYNC_SECRET_TEST", "leaked");
        let action = host
            .run_plugin("envcheck", &sample_input("hi"))
            .await
            .unwrap();
        std::env::remove_var("UNISYNC_SECRET_TEST");
        assert_eq!(
            action,
            PluginAction::ReplaceClipboard {
                text: "CLEAN".into(),
                html: None
            }
        );
    }

    #[test]
    fn manifest_arguments_stay_inside_the_plugin_folder() {
        for outside in [
            "../x.js",
            "lib/../../x.js",
            "/opt/x.js",
            "C:\\x.js",
            "\\\\host\\share\\x.js",
            "~/x.js",
            "--require=../x.js",
            "-r/opt/x.js",
            "file:///opt/x.mjs",
        ] {
            assert!(argument_leaves_plugin_dir(outside), "{outside}");
        }
        for inside in ["index.js", "./main.py", "lib/run.js", "-u", "--pretty", "--indent=2", "a..b"] {
            assert!(!argument_leaves_plugin_dir(inside), "{inside}");
        }
    }
}
