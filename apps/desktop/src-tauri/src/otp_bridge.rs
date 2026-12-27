//! Desktop OTP bridge helpers:
//! - Sealed local credential storage for opt-in IMAP email OTP bridging (Windows DPAPI / Unix AEAD 0600)
//! - Browser Native Messaging host registration for Chrome, Edge, Brave, Chromium, and Firefox
//! - Floating OTP Pill work-area positioning & tracked ephemeral clipboard auto-clear state
//! - Strict action-URL validation for Smart View contextual chips (`http`, `https`, `mailto`, `tel`)

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use unisync_core::ImapOtpConfig;
use uuid::Uuid;

pub(crate) const NATIVE_HOST_NAME: &str = "org.unisync.host";
pub(crate) const FIREFOX_EXTENSION_ID: &str = "extension@unisync.org";
const IMAP_VAULT_FILENAME: &str = "imap_otp.vault";
#[cfg(not(windows))]
const IMAP_KEY_FILENAME: &str = ".imap_otp.key";
#[cfg(not(windows))]
const IMAP_VAULT_AAD: &[u8] = b"unisync-desktop-imap-otp-v1";

// -----------------------------------------------------------------------------
// Redacted IMAP DTOs & Sealed OS Credential Storage (Never Plaintext Prefs!)
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ImapOtpConfigInput {
    #[serde(default)]
    pub enabled: bool,
    pub host: String,
    #[serde(default = "default_imap_port")]
    pub port: u16,
    pub username: String,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub clear_password: bool,
    #[serde(default = "default_mailbox")]
    pub mailbox: String,
    #[serde(default = "default_poll_interval_secs")]
    pub poll_interval_secs: u64,
    #[serde(default = "default_true")]
    pub use_idle: bool,
    #[serde(default = "default_true")]
    pub use_tls: bool,
}

fn default_imap_port() -> u16 {
    993
}

fn default_mailbox() -> String {
    "INBOX".to_string()
}

fn default_poll_interval_secs() -> u64 {
    15
}

fn default_true() -> bool {
    true
}

/// Redacted IMAP OTP summary safe to send to the Desktop WebView (never includes password).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct ImapOtpSummaryDto {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub has_password: bool,
    pub mailbox: String,
    pub poll_interval_secs: u64,
    pub use_idle: bool,
    pub use_tls: bool,
    pub running: bool,
    pub last_error: Option<String>,
}

impl Default for ImapOtpSummaryDto {
    fn default() -> Self {
        let def = ImapOtpConfig::default();
        Self {
            enabled: false,
            host: def.host,
            port: def.port,
            username: def.username,
            has_password: false,
            mailbox: def.mailbox,
            poll_interval_secs: def.poll_interval_secs,
            use_idle: def.use_idle,
            use_tls: def.use_tls,
            running: false,
            last_error: None,
        }
    }
}

impl ImapOtpSummaryDto {
    pub(crate) fn from_config(
        cfg: &ImapOtpConfig,
        running: bool,
        last_error: Option<String>,
    ) -> Self {
        Self {
            enabled: cfg.enabled,
            host: cfg.host.clone(),
            port: cfg.port,
            username: cfg.username.clone(),
            has_password: !cfg.password.is_empty(),
            mailbox: cfg.mailbox.clone(),
            poll_interval_secs: cfg.poll_interval_secs,
            use_idle: cfg.use_idle,
            use_tls: cfg.use_tls,
            running,
            last_error,
        }
    }
}

/// Merges an incoming frontend IMAP form payload with any previously vaulted credentials so
/// leaving `password` empty preserves the saved app password unless `clear_password` is true.
pub(crate) fn merge_imap_input(
    input: ImapOtpConfigInput,
    existing: Option<&ImapOtpConfig>,
) -> ImapOtpConfig {
    let password = if input.clear_password {
        String::new()
    } else {
        match input.password.as_deref() {
            Some(p) if !p.is_empty() => p.to_string(),
            _ => existing.map(|e| e.password.clone()).unwrap_or_default(),
        }
    };
    let mailbox = if input.mailbox.trim().is_empty() {
        default_mailbox()
    } else {
        input.mailbox.trim().to_string()
    };
    ImapOtpConfig {
        enabled: input.enabled,
        host: input.host.trim().to_string(),
        port: if input.port == 0 {
            default_imap_port()
        } else {
            input.port
        },
        username: input.username.trim().to_string(),
        password,
        mailbox,
        poll_interval_secs: input.poll_interval_secs.clamp(5, 300),
        use_idle: input.use_idle,
        use_tls: input.use_tls,
    }
}

fn write_atomic_private_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension(format!("tmp.{}", Uuid::new_v4().simple()));
    let mut file = {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(&tmp).map_err(|e| e.to_string())?
    };
    if let Err(err) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&tmp);
        return Err(err.to_string());
    }
    drop(file);
    fs::rename(&tmp, path).map_err(|err| {
        let _ = fs::remove_file(&tmp);
        err.to_string()
    })
}

#[cfg(windows)]
mod imap_seal {
    use std::ffi::c_void;
    use std::path::Path;
    use std::ptr;
    use zeroize::{Zeroize, Zeroizing};

    const ENTROPY: &[u8] = b"unisync.desktop.imap_otp.v1";
    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x01;

    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }

    #[link(name = "crypt32")]
    extern "system" {
        fn CryptProtectData(
            p_data_in: *const DataBlob,
            sz_data_descr: *const u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *mut c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;
        fn CryptUnprotectData(
            p_data_in: *const DataBlob,
            ppsz_data_descr: *mut *mut u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *mut c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
        fn GetLastError() -> u32;
    }

    pub(super) fn seal(_data_dir: &Path, plaintext: &[u8]) -> Result<Vec<u8>, String> {
        let len = u32::try_from(plaintext.len()).map_err(|_| "IMAP config too large".to_string())?;
        let mut in_buf = Zeroizing::new(plaintext.to_vec());
        let mut entropy_buf = ENTROPY.to_vec();
        let in_blob = DataBlob {
            cb_data: len,
            pb_data: in_buf.as_mut_ptr(),
        };
        let entropy_blob = DataBlob {
            cb_data: entropy_buf.len() as u32,
            pb_data: entropy_buf.as_mut_ptr(),
        };
        let mut out_blob = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        let descr: Vec<u16> = "UniSync IMAP OTP Credentials"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let ok = unsafe {
            CryptProtectData(
                &in_blob,
                descr.as_ptr(),
                &entropy_blob,
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            return Err(format!("Windows DPAPI CryptProtectData failed (error {code})"));
        }
        let sealed = unsafe {
            let slice = std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize);
            let out = slice.to_vec();
            LocalFree(out_blob.pb_data as *mut c_void);
            out
        };
        Ok(sealed)
    }

    pub(super) fn unseal(_data_dir: &Path, ciphertext: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
        let len =
            u32::try_from(ciphertext.len()).map_err(|_| "IMAP vault payload too large".to_string())?;
        let mut in_buf = ciphertext.to_vec();
        let mut entropy_buf = ENTROPY.to_vec();
        let in_blob = DataBlob {
            cb_data: len,
            pb_data: in_buf.as_mut_ptr(),
        };
        let entropy_blob = DataBlob {
            cb_data: entropy_buf.len() as u32,
            pb_data: entropy_buf.as_mut_ptr(),
        };
        let mut out_blob = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        let ok = unsafe {
            CryptUnprotectData(
                &in_blob,
                ptr::null_mut(),
                &entropy_blob,
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            return Err(format!(
                "Windows DPAPI CryptUnprotectData failed (error {code})"
            ));
        }
        let plain = unsafe {
            let slice = std::slice::from_raw_parts_mut(out_blob.pb_data, out_blob.cb_data as usize);
            let out = Zeroizing::new(slice.to_vec());
            slice.zeroize();
            LocalFree(out_blob.pb_data as *mut c_void);
            out
        };
        Ok(plain)
    }
}

#[cfg(not(windows))]
mod imap_seal {
    use super::{write_atomic_private_file, IMAP_KEY_FILENAME, IMAP_VAULT_AAD};
    use std::fs;
    use std::path::Path;
    use unisync_core::{chacha_open, chacha_seal};
    use uuid::Uuid;
    use zeroize::Zeroizing;

    fn load_or_create_key(data_dir: &Path) -> Result<Zeroizing<[u8; 32]>, String> {
        let key_path = data_dir.join(IMAP_KEY_FILENAME);
        match fs::read(&key_path) {
            Ok(bytes) => {
                let bytes = Zeroizing::new(bytes);
                let mut key = Zeroizing::new([0u8; 32]);
                if bytes.len() != key.len() {
                    return Err("The IMAP credentials key is damaged.".into());
                }
                key.copy_from_slice(&bytes);
                return Ok(key);
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(format!("Unable to read the IMAP credentials key: {err}")),
        }
        if data_dir.join(super::IMAP_VAULT_FILENAME).exists() {
            return Err("The saved IMAP credentials key is missing.".into());
        }
        // Generate a fresh 256-bit key using two OS-backed UUIDv4s (Stage 3 can optionally
        // bind this 32-byte key into Apple Keychain on macOS).
        let mut key = Zeroizing::new([0u8; 32]);
        key[..16].copy_from_slice(Uuid::new_v4().as_bytes());
        key[16..].copy_from_slice(Uuid::new_v4().as_bytes());
        write_atomic_private_file(&key_path, key.as_slice())?;
        Ok(key)
    }

    pub(super) fn seal(data_dir: &Path, plaintext: &[u8]) -> Result<Vec<u8>, String> {
        let key = load_or_create_key(data_dir)?;
        chacha_seal(&key, IMAP_VAULT_AAD, plaintext).map_err(|e| e.to_string())
    }

    pub(super) fn unseal(data_dir: &Path, ciphertext: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
        let key = load_or_create_key(data_dir)?;
        let plain = chacha_open(&key, IMAP_VAULT_AAD, ciphertext).map_err(|e| e.to_string())?;
        Ok(Zeroizing::new(plain))
    }
}

#[cfg(windows)]
pub(crate) fn seal_windows_secret(data_dir: &Path, plaintext: &[u8]) -> Result<Vec<u8>, String> {
    imap_seal::seal(data_dir, plaintext)
}

#[cfg(windows)]
pub(crate) fn unseal_windows_secret(
    data_dir: &Path,
    bytes: &[u8],
) -> Result<zeroize::Zeroizing<Vec<u8>>, String> {
    imap_seal::unseal(data_dir, bytes)
}

pub(crate) fn save_sealed_imap_config(data_dir: &Path, cfg: &ImapOtpConfig) -> Result<(), String> {
    let plaintext = zeroize::Zeroizing::new(serde_json::to_vec(cfg).map_err(|e| e.to_string())?);
    let sealed = imap_seal::seal(data_dir, &plaintext)?;
    write_atomic_private_file(&data_dir.join(IMAP_VAULT_FILENAME), &sealed)
}

pub(crate) fn load_sealed_imap_config(data_dir: &Path) -> Result<Option<ImapOtpConfig>, String> {
    let path = data_dir.join(IMAP_VAULT_FILENAME);
    if !path.exists() {
        return Ok(None);
    }
    let sealed = fs::read(&path).map_err(|e| e.to_string())?;
    let plain = imap_seal::unseal(data_dir, &sealed)?;
    let cfg: ImapOtpConfig = serde_json::from_slice(&plain).map_err(|e| e.to_string())?;
    Ok(Some(cfg))
}

pub(crate) fn delete_sealed_imap_config(data_dir: &Path) -> Result<(), String> {
    let path = data_dir.join(IMAP_VAULT_FILENAME);
    if path.exists() {
        fs::remove_file(&path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

// -----------------------------------------------------------------------------
// Tracked Ephemeral OTP Clipboard State (for Verified Auto-Clear)
// -----------------------------------------------------------------------------

#[derive(Debug, Default)]
pub(crate) struct TrackedClipboardOtps {
    by_item: HashMap<Uuid, Vec<String>>,
}

impl TrackedClipboardOtps {
    pub(crate) fn track(&mut self, item_id: Uuid, code: &str, normalized_code: &str) {
        let mut variants = Vec::new();
        let c = code.trim();
        if !c.is_empty() {
            variants.push(c.to_string());
        }
        let n = normalized_code.trim();
        if !n.is_empty() && !variants.iter().any(|v| v == n) {
            variants.push(n.to_string());
        }
        if !variants.is_empty() {
            self.by_item.insert(item_id, variants);
        }
    }

    pub(crate) fn take(&mut self, item_id: Uuid) -> Vec<String> {
        self.by_item.remove(&item_id).unwrap_or_default()
    }

    pub(crate) fn tracked_ids(&self) -> Vec<Uuid> {
        self.by_item.keys().copied().collect()
    }
}

// -----------------------------------------------------------------------------
// Floating OTP Pill Geometry Helper
// -----------------------------------------------------------------------------

/// Computes bottom-right work-area physical coordinates `(x, y)` for the compact floating OTP Pill,
/// keeping the pill strictly inside the primary monitor work area with a clean margin.
#[allow(dead_code)]
pub(crate) fn compute_otp_pill_position(
    work_origin: (i32, i32),
    work_size: (u32, u32),
    pill_size: (u32, u32),
    margin: i32,
) -> (i32, i32) {
    let wx = work_origin.0;
    let wy = work_origin.1;
    let ww = work_size.0 as i32;
    let wh = work_size.1 as i32;
    let pw = pill_size.0 as i32;
    let ph = pill_size.1 as i32;
    let x = (wx + ww - pw - margin).max(wx + margin.min(8));
    let y = (wy + wh - ph - margin).max(wy + margin.min(8));
    (x, y)
}

// -----------------------------------------------------------------------------
// Strict Entity Action URL Validator (`http`, `https`, `mailto`, `tel`)
// -----------------------------------------------------------------------------

pub(crate) fn validate_entity_action_url(raw: &str) -> Result<tauri::Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err("Invalid action link".into());
    }
    let url = tauri::Url::parse(trimmed).map_err(|e| format!("Invalid action link: {e}"))?;
    match url.scheme() {
        "http" | "https" => {
            if url.host_str().is_none_or(str::is_empty) {
                return Err("Web links must include a host name".into());
            }
            Ok(url)
        }
        "mailto" => {
            let addr = url.path().trim();
            if addr.is_empty() || !addr.contains('@') {
                return Err("Invalid email address".into());
            }
            Ok(url)
        }
        "tel" => {
            let num = url.path().trim();
            if !num.chars().any(|c| c.is_ascii_digit()) {
                return Err("Invalid phone number".into());
            }
            Ok(url)
        }
        _ => Err("Only HTTP, HTTPS, mailto, and tel actions are allowed".into()),
    }
}

// -----------------------------------------------------------------------------
// Browser Native Messaging Host Registration (`org.unisync.host`)
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct NativeHostRegistrationDto {
    pub host_name: String,
    pub registered: bool,
    pub launcher_path: String,
    pub unisync_binary: Option<String>,
    pub registered_browsers: Vec<String>,
    pub manifest_paths: Vec<String>,
    pub chrome_extension_ids: Vec<String>,
    pub warning: Option<String>,
}

/// Normalizes and validates Chromium extension IDs (32 lowercase characters in `a..=p`).
/// Accepts either bare IDs (`abcdefghijklmnopabcdefghijklmnop`) or full `chrome-extension://<id>/` origins.
pub(crate) fn normalize_chrome_extension_ids(raw_ids: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for raw in raw_ids {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let stripped = trimmed
            .strip_prefix("chrome-extension://")
            .unwrap_or(trimmed)
            .trim_end_matches('/');
        let lower = stripped.to_ascii_lowercase();
        let valid = lower.len() == 32 && lower.bytes().all(|b| (b'a'..=b'p').contains(&b));
        if !valid {
            return Err(format!(
                "Invalid Chromium extension ID '{trimmed}' (expected 32 characters a–p)"
            ));
        }
        if !out.contains(&lower) {
            out.push(lower);
        }
    }
    Ok(out)
}

pub(crate) fn resolve_unisync_cli_binary() -> Option<PathBuf> {
    let exe_name = if cfg!(windows) {
        "unisync.exe"
    } else {
        "unisync"
    };

    if let Ok(current) = std::env::current_exe() {
        if let Some(dir) = current.parent() {
            let sibling = dir.join(exe_name);
            if sibling.is_file() {
                return Some(sibling);
            }
            // Workspace dev layout: apps/desktop/src-tauri/target/{debug,release} vs target/{debug,release}
            for ancestor in dir.ancestors().take(5) {
                for profile in ["release", "debug"] {
                    let candidate = ancestor.join("target").join(profile).join(exe_name);
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(exe_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn validate_safe_launcher_path(path_str: &str) -> Result<(), String> {
    if path_str.is_empty()
        || path_str.chars().any(|c| {
            c.is_control()
                || matches!(c, '"' | '&' | '|' | '<' | '>' | '%' | '!' | '`' | '$' | ';')
        })
    {
        return Err("Refusing to write native host launcher with unsafe path characters".into());
    }
    Ok(())
}

pub(crate) fn build_native_host_manifests(
    launcher_path: &Path,
    chrome_extension_ids: &[String],
) -> (serde_json::Value, serde_json::Value) {
    let launcher_str = launcher_path.to_string_lossy().to_string();
    let allowed_origins: Vec<String> = chrome_extension_ids
        .iter()
        .map(|id| format!("chrome-extension://{id}/"))
        .collect();

    let chromium = serde_json::json!({
        "name": NATIVE_HOST_NAME,
        "description": "UniSync local encrypted clipboard & OTP bridge",
        "path": launcher_str,
        "type": "stdio",
        "allowed_origins": allowed_origins,
    });
    let firefox = serde_json::json!({
        "name": NATIVE_HOST_NAME,
        "description": "UniSync local encrypted clipboard & OTP bridge",
        "path": launcher_str,
        "type": "stdio",
        "allowed_extensions": [FIREFOX_EXTENSION_ID],
    });
    (chromium, firefox)
}

fn native_host_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("native-host")
}

fn launcher_script_path(data_dir: &Path) -> PathBuf {
    if cfg!(windows) {
        native_host_dir(data_dir).join("unisync-native-host.cmd")
    } else {
        native_host_dir(data_dir).join("unisync-native-host.sh")
    }
}

fn write_native_host_launcher(
    data_dir: &Path,
    binary: Option<&Path>,
) -> Result<PathBuf, String> {
    let dir = native_host_dir(data_dir);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let launcher = launcher_script_path(data_dir);
    let target_cmd = binary
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "unisync.exe".to_string()
            } else {
                "unisync".to_string()
            }
        });
    validate_safe_launcher_path(&target_cmd)?;

    #[cfg(windows)]
    {
        let script = format!("@echo off\r\n\"{target_cmd}\" native-host\r\n");
        fs::write(&launcher, script).map_err(|e| e.to_string())?;
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = format!("#!/bin/sh\nexec \"{target_cmd}\" native-host\n");
        fs::write(&launcher, script).map_err(|e| e.to_string())?;
        fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())?;
    }
    Ok(launcher)
}

#[cfg(windows)]
fn register_windows_hkcu_host(subkey: &str, manifest_path: &Path) -> Result<(), String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    let to_wide = |s: &OsStr| -> Vec<u16> { s.encode_wide().chain(std::iter::once(0)).collect() };
    let wide_key = to_wide(OsStr::new(subkey));
    let wide_val = to_wide(manifest_path.as_os_str());
    let mut hkey = HKEY::default();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(wide_key.as_ptr()),
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    };
    if status.is_err() {
        return Err(format!(
            "Failed creating registry key HKCU\\{subkey}: {status:?}"
        ));
    }
    let val_bytes = unsafe {
        std::slice::from_raw_parts(wide_val.as_ptr() as *const u8, wide_val.len() * 2)
    };
    let set_status = unsafe { RegSetValueExW(hkey, PCWSTR::null(), Some(0), REG_SZ, Some(val_bytes)) };
    let _ = unsafe { RegCloseKey(hkey) };
    if set_status.is_err() {
        return Err(format!(
            "Failed writing manifest path to HKCU\\{subkey}: {set_status:?}"
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn has_windows_hkcu_host(subkey: &str) -> bool {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    };

    let wide_key: Vec<u16> = OsStr::new(subkey)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut hkey = HKEY::default();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(wide_key.as_ptr()),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
    };
    if status.is_ok() {
        let _ = unsafe { RegCloseKey(hkey) };
        true
    } else {
        false
    }
}

#[cfg(windows)]
const WINDOWS_BROWSER_KEYS: [(&str, &str, bool); 5] = [
    (
        "Chrome",
        r"Software\Google\Chrome\NativeMessagingHosts\org.unisync.host",
        false,
    ),
    (
        "Edge",
        r"Software\Microsoft\Edge\NativeMessagingHosts\org.unisync.host",
        false,
    ),
    (
        "Brave",
        r"Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\org.unisync.host",
        false,
    ),
    (
        "Chromium",
        r"Software\Chromium\NativeMessagingHosts\org.unisync.host",
        false,
    ),
    (
        "Firefox",
        r"Software\Mozilla\NativeMessagingHosts\org.unisync.host",
        true,
    ),
];

#[cfg(not(windows))]
fn unix_browser_manifest_targets() -> Vec<(&'static str, PathBuf, bool)> {
    let Some(home) = directories::UserDirs::new().map(|u| u.home_dir().to_path_buf()) else {
        return Vec::new();
    };
    let filename = format!("{NATIVE_HOST_NAME}.json");
    #[cfg(target_os = "macos")]
    {
        let app_support = home.join("Library").join("Application Support");
        vec![
            (
                "Chrome",
                app_support
                    .join("Google")
                    .join("Chrome")
                    .join("NativeMessagingHosts")
                    .join(&filename),
                false,
            ),
            (
                "Edge",
                app_support
                    .join("Microsoft Edge")
                    .join("NativeMessagingHosts")
                    .join(&filename),
                false,
            ),
            (
                "Brave",
                app_support
                    .join("BraveSoftware")
                    .join("Brave-Browser")
                    .join("NativeMessagingHosts")
                    .join(&filename),
                false,
            ),
            (
                "Chromium",
                app_support
                    .join("Chromium")
                    .join("NativeMessagingHosts")
                    .join(&filename),
                false,
            ),
            (
                "Firefox",
                app_support
                    .join("Mozilla")
                    .join("NativeMessagingHosts")
                    .join(&filename),
                true,
            ),
        ]
    }
    #[cfg(not(target_os = "macos"))]
    {
        let config = home.join(".config");
        vec![
            (
                "Chrome",
                config
                    .join("google-chrome")
                    .join("NativeMessagingHosts")
                    .join(&filename),
                false,
            ),
            (
                "Edge",
                config
                    .join("microsoft-edge")
                    .join("NativeMessagingHosts")
                    .join(&filename),
                false,
            ),
            (
                "Brave",
                config
                    .join("BraveSoftware")
                    .join("Brave-Browser")
                    .join("NativeMessagingHosts")
                    .join(&filename),
                false,
            ),
            (
                "Chromium",
                config
                    .join("chromium")
                    .join("NativeMessagingHosts")
                    .join(&filename),
                false,
            ),
            (
                "Firefox",
                home.join(".mozilla")
                    .join("native-messaging-hosts")
                    .join(&filename),
                true,
            ),
        ]
    }
}

pub(crate) fn register_browser_native_host(
    data_dir: &Path,
    chrome_extension_ids: &[String],
    binary: &Path,
) -> Result<NativeHostRegistrationDto, String> {
    let normalized_ids = normalize_chrome_extension_ids(chrome_extension_ids)?;
    let launcher = write_native_host_launcher(data_dir, Some(binary))?;
    let (chromium_manifest, firefox_manifest) =
        build_native_host_manifests(&launcher, &normalized_ids);

    let chromium_bytes =
        serde_json::to_vec_pretty(&chromium_manifest).map_err(|e| e.to_string())?;
    let firefox_bytes = serde_json::to_vec_pretty(&firefox_manifest).map_err(|e| e.to_string())?;

    let mut registered_browsers = Vec::new();
    let mut manifest_paths = Vec::new();

    #[cfg(windows)]
    {
        let dir = native_host_dir(data_dir);
        let chromium_path = dir.join(format!("{NATIVE_HOST_NAME}.json"));
        let firefox_path = dir.join(format!("{NATIVE_HOST_NAME}.firefox.json"));
        fs::write(&chromium_path, &chromium_bytes).map_err(|e| e.to_string())?;
        fs::write(&firefox_path, &firefox_bytes).map_err(|e| e.to_string())?;
        manifest_paths.push(chromium_path.to_string_lossy().to_string());
        manifest_paths.push(firefox_path.to_string_lossy().to_string());

        for (browser, subkey, is_firefox) in WINDOWS_BROWSER_KEYS {
            if !is_firefox && normalized_ids.is_empty() {
                // Still register the manifest so once an unpacked/store extension ID is added,
                // updating the JSON file immediately enables Chrome/Edge/Brave.
            }
            let manifest_target = if is_firefox {
                &firefox_path
            } else {
                &chromium_path
            };
            register_windows_hkcu_host(subkey, manifest_target)?;
            registered_browsers.push(browser.to_string());
        }
    }

    #[cfg(not(windows))]
    {
        for (browser, path, is_firefox) in unix_browser_manifest_targets() {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let payload = if is_firefox {
                &firefox_bytes
            } else {
                &chromium_bytes
            };
            fs::write(&path, payload).map_err(|e| e.to_string())?;
            registered_browsers.push(browser.to_string());
            manifest_paths.push(path.to_string_lossy().to_string());
        }
    }

    let mut warnings = Vec::new();
    if normalized_ids.is_empty() {
        warnings.push(
            "For Chrome, Edge, or Brave, add the extension ID and re-register. Open the extension to verify its connection."
                .to_string(),
        );
    }

    Ok(NativeHostRegistrationDto {
        host_name: NATIVE_HOST_NAME.to_string(),
        registered: !registered_browsers.is_empty(),
        launcher_path: launcher.to_string_lossy().to_string(),
        unisync_binary: Some(binary.to_string_lossy().to_string()),
        registered_browsers,
        manifest_paths,
        chrome_extension_ids: normalized_ids,
        warning: if warnings.is_empty() {
            None
        } else {
            Some(warnings.join(" "))
        },
    })
}

pub(crate) async fn verify_native_host(data_dir: &Path) -> Result<PathBuf, String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let binary = resolve_unisync_cli_binary()
        .ok_or("The UniSync browser integration executable is missing. Install a complete UniSync package before registering the extension.")?;
    let mut command = tokio::process::Command::new(&binary);
    command
        .arg("native-host")
        .env("UNISYNC_DATA_DIR", data_dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000);

    let responsive = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let mut child = command.spawn().ok()?;
        let mut input = child.stdin.take()?;
        let mut output = child.stdout.take()?;
        let request = br#"{"id":"registration","op":"ping"}"#;
        input
            .write_all(&(request.len() as u32).to_le_bytes())
            .await
            .ok()?;
        input.write_all(request).await.ok()?;
        drop(input);
        let length = output.read_u32_le().await.ok()? as usize;
        if length == 0 || length > 1_048_576 {
            return None;
        }
        let mut body = vec![0; length];
        output.read_exact(&mut body).await.ok()?;
        let response: serde_json::Value = serde_json::from_slice(&body).ok()?;
        let status = child.wait().await.ok()?;
        Some(
            status.success()
                && response["id"] == "registration"
                && response["ok"] == true
                && response["data"]["desktop_active"] == true,
        )
    })
    .await;
    if matches!(responsive, Ok(Some(true))) {
        Ok(binary)
    } else {
        Err("The browser integration executable could not connect to UniSync.".into())
    }
}

pub(crate) fn inspect_native_host_status(
    data_dir: &Path,
    saved_extension_ids: &[String],
) -> (bool, Vec<String>, Option<String>) {
    let launcher = launcher_script_path(data_dir);
    let binary = resolve_unisync_cli_binary().map(|p| p.to_string_lossy().to_string());
    if binary.is_none() || !launcher.is_file() {
        return (false, Vec::new(), binary);
    }
    let mut browsers = Vec::new();
    #[cfg(windows)]
    {
        for (browser, subkey, _is_firefox) in WINDOWS_BROWSER_KEYS {
            if has_windows_hkcu_host(subkey) {
                browsers.push(browser.to_string());
            }
        }
    }
    #[cfg(not(windows))]
    {
        for (browser, path, _is_firefox) in unix_browser_manifest_targets() {
            if path.is_file() {
                browsers.push(browser.to_string());
            }
        }
    }
    let _ = saved_extension_ids;
    (!browsers.is_empty(), browsers, binary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(windows))]
    #[test]
    fn unreadable_imap_key_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join(IMAP_KEY_FILENAME);
        fs::write(&key, b"corrupt key").unwrap();
        fs::write(dir.path().join(IMAP_VAULT_FILENAME), b"saved credentials").unwrap();
        assert!(load_sealed_imap_config(dir.path()).is_err());
        assert_eq!(fs::read(key).unwrap(), b"corrupt key");
    }

    #[test]
    fn imap_credential_vault_roundtrips_and_never_stores_plaintext_password() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cfg = ImapOtpConfig {
            enabled: true,
            host: "imap.example.com".into(),
            port: 993,
            username: "user@example.com".into(),
            password: "super-secret-app-password-9999".into(),
            mailbox: "INBOX".into(),
            poll_interval_secs: 15,
            use_idle: true,
            use_tls: true,
        };
        save_sealed_imap_config(dir.path(), &cfg).expect("seal IMAP config");

        let raw_on_disk = fs::read(dir.path().join(IMAP_VAULT_FILENAME)).expect("read vault");
        assert!(
            !String::from_utf8_lossy(&raw_on_disk).contains("super-secret-app-password-9999"),
            "IMAP password must NEVER be stored in plaintext on disk"
        );

        let loaded = load_sealed_imap_config(dir.path())
            .expect("load IMAP config")
            .expect("present");
        assert_eq!(loaded, cfg);

        // Blank password update preserves existing vaulted password unless clear_password=true.
        let merged = merge_imap_input(
            ImapOtpConfigInput {
                enabled: true,
                host: "imap.example.com".into(),
                port: 993,
                username: "user@example.com".into(),
                password: None,
                clear_password: false,
                mailbox: "INBOX".into(),
                poll_interval_secs: 20,
                use_idle: true,
                use_tls: true,
            },
            Some(&loaded),
        );
        assert_eq!(merged.password, "super-secret-app-password-9999");
        assert_eq!(merged.poll_interval_secs, 20);

        let summary = ImapOtpSummaryDto::from_config(&merged, true, None);
        let summary_json = serde_json::to_string(&summary).unwrap();
        assert!(!summary_json.contains("super-secret-app-password-9999"));
        assert!(summary.has_password);

        delete_sealed_imap_config(dir.path()).expect("delete vault");
        assert!(load_sealed_imap_config(dir.path()).unwrap().is_none());
    }

    #[test]
    fn chrome_extension_id_validation_and_manifest_generation_work() {
        let id = "abcdefghijklmnopabcdefghijklmnop";
        let normalized = normalize_chrome_extension_ids(&[
            format!("chrome-extension://{id}/"),
            id.to_uppercase(),
            "   ".into(),
        ])
        .expect("valid IDs");
        assert_eq!(normalized, vec![id.to_string()]);

        assert!(normalize_chrome_extension_ids(&["not-a-valid-id".into()]).is_err());
        assert!(normalize_chrome_extension_ids(&["zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz".into()]).is_err());

        let (chromium, firefox) =
            build_native_host_manifests(Path::new("/opt/unisync-native-host"), &normalized);
        assert_eq!(chromium["name"], NATIVE_HOST_NAME);
        assert_eq!(chromium["type"], "stdio");
        assert_eq!(
            chromium["allowed_origins"][0],
            format!("chrome-extension://{id}/")
        );
        assert_eq!(firefox["allowed_extensions"][0], FIREFOX_EXTENSION_ID);
    }

    #[test]
    fn otp_pill_positioning_stays_within_work_area_and_validates_action_urls() {
        let (x, y) = compute_otp_pill_position((0, 0), (1920, 1040), (388, 126), 18);
        assert_eq!((x, y), (1920 - 388 - 18, 1040 - 126 - 18));

        // Tiny work area still clamps safely inside origin.
        let (cx, cy) = compute_otp_pill_position((100, 50), (300, 100), (388, 126), 18);
        assert_eq!((cx, cy), (108, 58));

        assert!(validate_entity_action_url("https://github.com/login").is_ok());
        assert!(validate_entity_action_url("mailto:ops@unisync.org").is_ok());
        assert!(validate_entity_action_url("tel:+14155550199").is_ok());
        assert!(validate_entity_action_url("javascript:alert(1)").is_err());
        assert!(validate_entity_action_url("file:///C:/Windows/calc.exe").is_err());
        assert!(validate_entity_action_url("mailto:invalid").is_err());
        assert!(validate_entity_action_url("tel:abc").is_err());
    }

    #[test]
    fn tracked_clipboard_otps_deduplicates_and_clears_on_take() {
        let mut tracker = TrackedClipboardOtps::default();
        let id = Uuid::now_v7();
        tracker.track(id, "G-482910", "482910");
        let codes = tracker.take(id);
        assert_eq!(codes, vec!["G-482910".to_string(), "482910".to_string()]);
        assert!(tracker.take(id).is_empty());
    }
}
