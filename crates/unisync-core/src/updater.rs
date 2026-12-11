//! Unified Sparkle 2.0 Appcast & Ed25519 self-update engine for UniSync.
//!
//! 100% compatible with Sparkle 2 (`https://sparkle-project.org`):
//! - Parses standard Sparkle 2.0 RSS `appcast.xml` feeds (`sparkle:version`,
//!   `sparkle:shortVersionString`, `sparkle:os`, `sparkle:edSignature`, `sparkle:channel`,
//!   `sparkle:minimumSystemVersion`, release notes `<description>`, and optional `unisync:arch`
//!   + `unisync:sha256`).
//! - Verifies and generates **pure RFC 8032 Ed25519** signatures directly over raw archive bytes
//!   using 32-byte Base64 seeds/public keys — byte-for-byte compatible with Sparkle 2's
//!   `generate_keys -x`, `sign_update`, and `SUSignatureVerifier.m` (`ed25519_verify`).
//! - On bundled macOS `.app` builds with `Sparkle.framework`, native `SPUStandardUpdaterController`
//!   handles the UI and `.app` replacement directly using the exact same `appcast.xml` and
//!   `SUPublicEDKey`. On Windows, Linux, Android, iOS, CLI, and macOS dev builds, this Rust engine
//!   downloads, verifies Ed25519 signatures (fail-closed!), and hands off installation safely.

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use thiserror::Error;
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

/// Maximum Sparkle appcast XML size accepted (2 MiB).
const MAX_APPCAST_BYTES: usize = 2 * 1024 * 1024;
/// Maximum downloaded update package size accepted (512 MiB).
const MAX_UPDATE_BYTES: u64 = 512 * 1024 * 1024;

/// Default $0 GitHub Releases Sparkle Appcast URL for UniSync.
pub const DEFAULT_SPARKLE_FEED_URL: &str =
    "https://github.com/prabeshbhetwal/unisync/releases/latest/download/appcast.xml";

/// Optional compile-time pinned Sparkle Ed25519 public key (`SUPublicEDKey` Base64).
/// Automatically injected from `SPARKLE_ED_PRIVATE_KEY` during signed GitHub Actions release builds.
pub const COMPILED_SPARKLE_PUBLIC_ED_KEY: Option<&str> =
    option_env!("UNISYNC_SPARKLE_PUBLIC_ED_KEY");

#[derive(Debug, Error)]
pub enum UpdateError {
    #[error("network request failed: {0}")]
    Http(String),
    #[error("invalid Sparkle appcast XML: {0}")]
    Parse(String),
    #[error("invalid Sparkle Ed25519 key or signature: {0}")]
    InvalidKeyOrSignature(String),
    #[error("Ed25519 signature verification failed — refusing to install unverified update")]
    SignatureInvalid,
    #[error("SHA-256 digest mismatch (expected {expected}, got {actual})")]
    Sha256Mismatch { expected: String, actual: String },
    #[error("downloaded size mismatch (expected {expected} bytes, got {actual} bytes)")]
    LengthMismatch { expected: u64, actual: u64 },
    #[error("refusing insecure non-HTTPS update URL: {0}")]
    InsecureUrl(String),
    #[error("no pinned Sparkle Ed25519 public key (SUPublicEDKey) configured in this build")]
    MissingPublicKey,
    #[error("no update available for this platform")]
    NoUpdateAvailable,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("install failed: {0}")]
    Install(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateTarget {
    /// Canonical OS name (`macos`, `windows`, `linux`, `android`, `ios`, `browser`).
    pub os: String,
    /// Canonical architecture (`aarch64`, `x86_64`, `arm64-v8a`, `universal`).
    pub arch: String,
}

impl UpdateTarget {
    pub fn current() -> Self {
        let os = if cfg!(target_os = "macos") {
            "macos"
        } else if cfg!(windows) {
            "windows"
        } else if cfg!(target_os = "android") {
            "android"
        } else if cfg!(target_os = "ios") {
            "ios"
        } else {
            "linux"
        };
        let arch = if cfg!(target_arch = "aarch64") {
            if os == "android" {
                "arm64-v8a"
            } else {
                "aarch64"
            }
        } else if cfg!(target_arch = "x86_64") {
            "x86_64"
        } else {
            std::env::consts::ARCH
        };
        Self {
            os: os.to_string(),
            arch: arch.to_string(),
        }
    }

    pub fn for_platform(os: impl Into<String>, arch: impl Into<String>) -> Self {
        Self {
            os: normalize_os(&os.into()),
            arch: normalize_arch(&arch.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SparkleEnclosure {
    pub url: String,
    pub length: u64,
    pub mime_type: String,
    pub os: Option<String>,
    pub arch: Option<String>,
    pub ed_signature: Option<String>,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SparkleItem {
    pub title: String,
    pub version: String,
    pub short_version: String,
    pub channel: Option<String>,
    pub minimum_system_version: Option<String>,
    pub pub_date: Option<String>,
    pub release_notes: Option<String>,
    pub enclosure: SparkleEnclosure,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub feed_url: String,
    pub backend: String,
    pub signature_verification_ready: bool,
    pub release_notes: Option<String>,
    pub pub_date: Option<String>,
    pub download_url: Option<String>,
    pub download_size_bytes: Option<u64>,
    pub ed_signature: Option<String>,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateDownloadResult {
    pub version: String,
    pub saved_path: PathBuf,
    pub size_bytes: u64,
    pub verified_ed25519: bool,
    pub sha256_hex: String,
}

/// Sparkle 2-compatible Ed25519 keypair (Base64 32-byte seed + Base64 32-byte `SUPublicEDKey`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SparkleKeypair {
    pub private_seed_b64: String,
    pub public_key_b64: String,
}

/// Returns the pinned Sparkle Ed25519 public key compiled into this binary (if non-empty).
pub fn pinned_sparkle_public_key() -> Option<&'static str> {
    COMPILED_SPARKLE_PUBLIC_ED_KEY
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

// -----------------------------------------------------------------------------
// Sparkle 2 Compatible Pure Ed25519 Keygen, Signing & Verification
// -----------------------------------------------------------------------------

/// Generates a fresh Sparkle 2-compatible Ed25519 keypair (`SUPublicEDKey` + private seed).
pub fn generate_sparkle_keypair() -> SparkleKeypair {
    let signing = SigningKey::generate(&mut OsRng);
    let verifying = signing.verifying_key();
    SparkleKeypair {
        private_seed_b64: B64.encode(signing.to_bytes()),
        public_key_b64: B64.encode(verifying.to_bytes()),
    }
}

fn parse_signing_key(private_seed_b64: &str) -> Result<SigningKey, UpdateError> {
    let raw = B64
        .decode(private_seed_b64.trim())
        .map_err(|e| UpdateError::InvalidKeyOrSignature(format!("bad base64 private key: {e}")))?;
    if raw.len() == 32 {
        let arr: [u8; 32] = raw.try_into().unwrap();
        Ok(SigningKey::from_bytes(&arr))
    } else if raw.len() == 64 {
        // Legacy 64-byte seed+pubkey blob: first 32 bytes are the Ed25519 seed
        let arr: [u8; 32] = raw[..32].try_into().unwrap();
        Ok(SigningKey::from_bytes(&arr))
    } else {
        Err(UpdateError::InvalidKeyOrSignature(format!(
            "expected 32-byte Ed25519 seed, got {} bytes",
            raw.len()
        )))
    }
}

fn parse_verifying_key(public_key_b64: &str) -> Result<VerifyingKey, UpdateError> {
    let raw = B64
        .decode(public_key_b64.trim())
        .map_err(|e| UpdateError::InvalidKeyOrSignature(format!("bad base64 public key: {e}")))?;
    if raw.len() != 32 {
        return Err(UpdateError::InvalidKeyOrSignature(format!(
            "expected 32-byte Ed25519 public key, got {} bytes",
            raw.len()
        )));
    }
    let arr: [u8; 32] = raw.try_into().unwrap();
    VerifyingKey::from_bytes(&arr)
        .map_err(|e| UpdateError::InvalidKeyOrSignature(format!("invalid Ed25519 point: {e}")))
}

/// Derives the Base64 `SUPublicEDKey` from a Base64 Sparkle Ed25519 private seed.
pub fn derive_sparkle_public_key(private_seed_b64: &str) -> Result<String, UpdateError> {
    let signing = parse_signing_key(private_seed_b64)?;
    Ok(B64.encode(signing.verifying_key().to_bytes()))
}

/// Computes a Sparkle 2 `sparkle:edSignature` (Base64 pure RFC 8032 Ed25519 signature) over raw bytes.
pub fn sign_update_bytes(private_seed_b64: &str, data: &[u8]) -> Result<String, UpdateError> {
    let signing = parse_signing_key(private_seed_b64)?;
    let sig = signing.sign(data);
    Ok(B64.encode(sig.to_bytes()))
}

/// Signs a release file and returns `(sparkle_ed_signature_b64, byte_length, sha256_hex)`.
pub fn sign_update_file(
    private_seed_b64: &str,
    path: &Path,
) -> Result<(String, u64, String), UpdateError> {
    let bytes = std::fs::read(path)?;
    let sig = sign_update_bytes(private_seed_b64, &bytes)?;
    let sha = hex::encode(Sha256::digest(&bytes));
    Ok((sig, bytes.len() as u64, sha))
}

/// Verifies a Sparkle 2 `sparkle:edSignature` against raw archive bytes using `SUPublicEDKey`.
pub fn verify_sparkle_ed25519_bytes(
    public_key_b64: &str,
    ed_signature_b64: &str,
    data: &[u8],
) -> Result<(), UpdateError> {
    let verifying = parse_verifying_key(public_key_b64)?;
    let sig_bytes = B64
        .decode(ed_signature_b64.trim())
        .map_err(|e| UpdateError::InvalidKeyOrSignature(format!("bad base64 signature: {e}")))?;
    if sig_bytes.len() != 64 {
        return Err(UpdateError::InvalidKeyOrSignature(format!(
            "expected 64-byte Ed25519 signature, got {} bytes",
            sig_bytes.len()
        )));
    }
    let arr: [u8; 64] = sig_bytes.try_into().unwrap();
    let sig = Signature::from_bytes(&arr);
    verifying
        .verify_strict(data, &sig)
        .map_err(|_| UpdateError::SignatureInvalid)
}

/// Verifies a downloaded update file against its Sparkle Ed25519 signature (and returns SHA-256 hex).
pub fn verify_sparkle_ed25519_file(
    public_key_b64: &str,
    ed_signature_b64: &str,
    path: &Path,
) -> Result<String, UpdateError> {
    let bytes = std::fs::read(path)?;
    verify_sparkle_ed25519_bytes(public_key_b64, ed_signature_b64, &bytes)?;
    Ok(hex::encode(Sha256::digest(&bytes)))
}

// -----------------------------------------------------------------------------
// Sparkle 2.0 RSS Appcast XML Parser & Generator
// -----------------------------------------------------------------------------

/// Parses a standard Sparkle 2.0 RSS `appcast.xml` document into structured [`SparkleItem`] entries.
pub fn parse_sparkle_appcast(xml: &str) -> Result<Vec<SparkleItem>, UpdateError> {
    let mut items = Vec::new();
    let mut cursor = xml;

    while let Some(start_idx) = find_tag_start(cursor, "item") {
        let after_open = &cursor[start_idx..];
        let Some(open_end) = after_open.find('>') else {
            return Err(UpdateError::Parse("unterminated <item> tag".into()));
        };
        let body_start = &after_open[open_end + 1..];
        let Some(close_idx) = body_start.find("</item>") else {
            return Err(UpdateError::Parse("missing </item> closing tag".into()));
        };
        let item_body = &body_start[..close_idx];
        cursor = &body_start[close_idx + "</item>".len()..];

        if let Some(enc_attrs) = extract_self_closing_or_open_attrs(item_body, "enclosure") {
            let url = get_attr(&enc_attrs, "url").unwrap_or_default();
            if url.is_empty() {
                continue;
            }
            let length = get_attr(&enc_attrs, "length")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let mime_type = get_attr(&enc_attrs, "type")
                .unwrap_or_else(|| "application/octet-stream".to_string());
            let os = get_attr(&enc_attrs, "sparkle:os")
                .or_else(|| extract_element_text(item_body, "sparkle:os"))
                .map(|s| normalize_os(&s));
            let arch = get_attr(&enc_attrs, "unisync:arch")
                .or_else(|| get_attr(&enc_attrs, "sparkle:arch"))
                .map(|s| normalize_arch(&s));
            let ed_signature = get_attr(&enc_attrs, "sparkle:edSignature");
            let sha256 = get_attr(&enc_attrs, "unisync:sha256");

            let version = extract_element_text(item_body, "sparkle:version")
                .or_else(|| get_attr(&enc_attrs, "sparkle:version"))
                .unwrap_or_default();
            let short_version = extract_element_text(item_body, "sparkle:shortVersionString")
                .or_else(|| get_attr(&enc_attrs, "sparkle:shortVersionString"))
                .unwrap_or_else(|| version.clone());

            if version.is_empty() && short_version.is_empty() {
                continue;
            }

            let title = extract_element_text(item_body, "title")
                .unwrap_or_else(|| format!("UniSync {short_version}"));
            let channel = extract_element_text(item_body, "sparkle:channel");
            let minimum_system_version =
                extract_element_text(item_body, "sparkle:minimumSystemVersion");
            let pub_date = extract_element_text(item_body, "pubDate");
            let release_notes = extract_element_text(item_body, "description");

            items.push(SparkleItem {
                title,
                version: if version.is_empty() {
                    short_version.clone()
                } else {
                    version
                },
                short_version,
                channel,
                minimum_system_version,
                pub_date,
                release_notes,
                enclosure: SparkleEnclosure {
                    url,
                    length,
                    mime_type,
                    os,
                    arch,
                    ed_signature,
                    sha256,
                },
            });
        }
    }

    Ok(items)
}

/// Generates a standards-compliant Sparkle 2.0 multi-platform `appcast.xml` feed.
pub fn generate_sparkle_appcast_xml(
    channel_title: &str,
    channel_link: &str,
    items: &[SparkleItem],
) -> String {
    let mut xml = String::new();
    xml.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n");
    xml.push_str(
        "<rss version=\"2.0\" xmlns:sparkle=\"http://www.andymatuschak.org/xml-namespaces/sparkle\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:unisync=\"https://github.com/prabeshbhetwal/unisync/ns\">\n",
    );
    xml.push_str("  <channel>\n");
    xml.push_str(&format!("    <title>{}</title>\n", xml_escape(channel_title)));
    xml.push_str(&format!("    <link>{}</link>\n", xml_escape(channel_link)));
    xml.push_str("    <description>Signed UniSync software updates (Sparkle 2.0 Appcast)</description>\n");
    xml.push_str("    <language>en</language>\n");

    for item in items {
        xml.push_str("    <item>\n");
        xml.push_str(&format!("      <title>{}</title>\n", xml_escape(&item.title)));
        xml.push_str(&format!(
            "      <sparkle:version>{}</sparkle:version>\n",
            xml_escape(&item.version)
        ));
        xml.push_str(&format!(
            "      <sparkle:shortVersionString>{}</sparkle:shortVersionString>\n",
            xml_escape(&item.short_version)
        ));
        if let Some(ch) = &item.channel {
            xml.push_str(&format!(
                "      <sparkle:channel>{}</sparkle:channel>\n",
                xml_escape(ch)
            ));
        }
        if let Some(min_sys) = &item.minimum_system_version {
            xml.push_str(&format!(
                "      <sparkle:minimumSystemVersion>{}</sparkle:minimumSystemVersion>\n",
                xml_escape(min_sys)
            ));
        }
        if let Some(pub_date) = &item.pub_date {
            xml.push_str(&format!(
                "      <pubDate>{}</pubDate>\n",
                xml_escape(pub_date)
            ));
        }
        if let Some(notes) = &item.release_notes {
            xml.push_str(&format!(
                "      <description><![CDATA[{}]]></description>\n",
                notes.replace("]]>", "]]]]><![CDATA[>")
            ));
        }
        xml.push_str("      <enclosure");
        xml.push_str(&format!(" url=\"{}\"", xml_escape(&item.enclosure.url)));
        xml.push_str(&format!(" length=\"{}\"", item.enclosure.length));
        xml.push_str(&format!(" type=\"{}\"", xml_escape(&item.enclosure.mime_type)));
        if let Some(os) = &item.enclosure.os {
            xml.push_str(&format!(" sparkle:os=\"{}\"", xml_escape(os)));
        }
        if let Some(arch) = &item.enclosure.arch {
            xml.push_str(&format!(" unisync:arch=\"{}\"", xml_escape(arch)));
        }
        if let Some(sig) = &item.enclosure.ed_signature {
            xml.push_str(&format!(" sparkle:edSignature=\"{}\"", xml_escape(sig)));
        }
        if let Some(sha) = &item.enclosure.sha256 {
            xml.push_str(&format!(" unisync:sha256=\"{}\"", xml_escape(sha)));
        }
        xml.push_str(" />\n");
        xml.push_str("    </item>\n");
    }

    xml.push_str("  </channel>\n");
    xml.push_str("</rss>\n");
    xml
}

/// Selects the highest matching update entry from a parsed Sparkle appcast for `target`.
pub fn select_best_update<'a>(
    items: &'a [SparkleItem],
    target: &UpdateTarget,
    allow_prerelease: bool,
) -> Option<&'a SparkleItem> {
    let want_os = normalize_os(&target.os);
    let want_arch = normalize_arch(&target.arch);

    items
        .iter()
        .filter(|item| {
            if !allow_prerelease && item.channel.is_some() {
                return false;
            }
            // Sparkle 2 default when `sparkle:os` is omitted is macOS
            let item_os = item
                .enclosure
                .os
                .as_deref()
                .map(normalize_os)
                .unwrap_or_else(|| "macos".to_string());
            if item_os != want_os {
                return false;
            }
            if let Some(item_arch) = item.enclosure.arch.as_deref().map(normalize_arch) {
                if item_arch != "universal" && item_arch != "any" && item_arch != want_arch {
                    return false;
                }
            }
            true
        })
        .max_by(|a, b| compare_versions(&a.short_version, &b.short_version))
}

/// Compares semantic/dotted versions (`0.2.0` > `0.1.9`, `1.0.0` > `1.0.0-beta.1`).
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let (a_core, a_pre) = split_version(a);
    let (b_core, b_pre) = split_version(b);
    let max_len = a_core.len().max(b_core.len());
    for i in 0..max_len {
        let av = a_core.get(i).copied().unwrap_or(0);
        let bv = b_core.get(i).copied().unwrap_or(0);
        match av.cmp(&bv) {
            Ordering::Equal => continue,
            ord => return ord,
        }
    }
    match (a_pre, b_pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(ap), Some(bp)) => ap.cmp(&bp),
    }
}

pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    compare_versions(candidate, current) == Ordering::Greater
}

fn split_version(raw: &str) -> (Vec<u64>, Option<String>) {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let (core, pre) = match trimmed.split_once('-') {
        Some((c, p)) => (c, Some(p.to_string())),
        None => (trimmed, None),
    };
    let nums = core
        .split('.')
        .map(|seg| seg.parse::<u64>().unwrap_or(0))
        .collect();
    (nums, pre)
}

fn normalize_os(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "macos" | "osx" | "darwin" | "mac" => "macos".to_string(),
        "windows" | "win" | "win32" | "win64" => "windows".to_string(),
        "linux" => "linux".to_string(),
        "android" => "android".to_string(),
        "ios" => "ios".to_string(),
        "browser" | "chrome" | "chromium" | "extension" => "browser".to_string(),
        other => other.to_string(),
    }
}

fn normalize_arch(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "arm64" | "aarch64" => "aarch64".to_string(),
        "arm64-v8a" => "arm64-v8a".to_string(),
        "x64" | "amd64" | "x86_64" => "x86_64".to_string(),
        "universal" | "all" | "any" => "universal".to_string(),
        other => other.to_string(),
    }
}

fn validate_update_url(url: &str) -> Result<reqwest::Url, UpdateError> {
    let parsed = reqwest::Url::parse(url.trim())
        .map_err(|_| UpdateError::InsecureUrl(url.to_string()))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(UpdateError::InsecureUrl(url.to_string()));
    }
    let Some(host) = parsed.host_str() else {
        return Err(UpdateError::InsecureUrl(url.to_string()));
    };
    match parsed.scheme() {
        "https" => Ok(parsed),
        "http" => {
            let is_loopback = host.eq_ignore_ascii_case("localhost")
                || host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback());
            if is_loopback {
                Ok(parsed)
            } else {
                Err(UpdateError::InsecureUrl(url.to_string()))
            }
        }
        _ => Err(UpdateError::InsecureUrl(url.to_string())),
    }
}

fn validate_update_redirect(
    previous: &[reqwest::Url],
    next: &reqwest::Url,
) -> Result<(), &'static str> {
    if previous.len() >= 5 {
        return Err("too many update redirects");
    }
    if validate_update_url(next.as_str()).is_err() {
        return Err("refusing insecure update redirect");
    }
    if previous.iter().any(|u| u.scheme() == "https") && next.scheme() != "https" {
        return Err("refusing HTTPS-to-HTTP update redirect downgrade");
    }
    Ok(())
}

fn build_update_client(
    user_agent: String,
    timeout: std::time::Duration,
) -> Result<reqwest::Client, UpdateError> {
    reqwest::Client::builder()
        .timeout(timeout)
        .user_agent(user_agent)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            match validate_update_redirect(attempt.previous(), attempt.url()) {
                Ok(()) => attempt.follow(),
                Err(msg) => attempt.error(msg),
            }
        }))
        .build()
        .map_err(|e| UpdateError::Http(e.to_string()))
}

// -----------------------------------------------------------------------------
// Async Appcast Check, Verified Streaming Download & Platform Install
// -----------------------------------------------------------------------------

/// Fetches a Sparkle 2.0 `appcast.xml` feed and checks whether a newer release exists for `target`.
pub async fn check_sparkle_appcast(
    feed_url: &str,
    current_version: &str,
    target: &UpdateTarget,
    public_key_b64: Option<&str>,
) -> Result<UpdateCheckResult, UpdateError> {
    let parsed_feed = validate_update_url(feed_url)?;

    let client = build_update_client(
        format!("UniSync/{current_version} Sparkle/2.0"),
        std::time::Duration::from_secs(15),
    )?;

    let mut resp = client
        .get(parsed_feed)
        .send()
        .await
        .map_err(|e| UpdateError::Http(e.to_string()))?;

    if !resp.status().is_success() {
        return Err(UpdateError::Http(format!(
            "appcast returned HTTP {}",
            resp.status()
        )));
    }
    if resp
        .content_length()
        .is_some_and(|len| len > MAX_APPCAST_BYTES as u64)
    {
        return Err(UpdateError::Http(format!(
            "appcast exceeds {} byte limit",
            MAX_APPCAST_BYTES
        )));
    }

    let mut raw_xml = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| UpdateError::Http(e.to_string()))?
    {
        if raw_xml.len().saturating_add(chunk.len()) > MAX_APPCAST_BYTES {
            return Err(UpdateError::Http(format!(
                "appcast exceeds {} byte limit",
                MAX_APPCAST_BYTES
            )));
        }
        raw_xml.extend_from_slice(&chunk);
    }
    let xml = String::from_utf8(raw_xml)
        .map_err(|e| UpdateError::Parse(format!("appcast is not valid UTF-8: {e}")))?;

    let items = parse_sparkle_appcast(&xml)?;
    let best = select_best_update(&items, target, false);

    let key_ready = public_key_b64
        .map(|k| !k.trim().is_empty())
        .unwrap_or(false);

    let backend = if target.os == "macos" {
        "Sparkle Appcast 2.0 (Ed25519)".to_string()
    } else {
        format!("Sparkle Appcast 2.0 (Ed25519 · {})", target.os)
    };

    match best {
        Some(item) => {
            let update_available = is_newer_version(&item.short_version, current_version);
            Ok(UpdateCheckResult {
                current_version: current_version.to_string(),
                latest_version: item.short_version.clone(),
                update_available,
                feed_url: feed_url.to_string(),
                backend,
                signature_verification_ready: key_ready,
                release_notes: item.release_notes.clone(),
                pub_date: item.pub_date.clone(),
                download_url: Some(item.enclosure.url.clone()),
                download_size_bytes: Some(item.enclosure.length),
                ed_signature: item.enclosure.ed_signature.clone(),
                sha256: item.enclosure.sha256.clone(),
            })
        }
        None => Ok(UpdateCheckResult {
            current_version: current_version.to_string(),
            latest_version: current_version.to_string(),
            update_available: false,
            feed_url: feed_url.to_string(),
            backend,
            signature_verification_ready: key_ready,
            release_notes: None,
            pub_date: None,
            download_url: None,
            download_size_bytes: None,
            ed_signature: None,
            sha256: None,
        }),
    }
}

/// Downloads an update package from a verified Sparkle [`UpdateCheckResult`], strictly verifies
/// its Ed25519 signature (`sparkle:edSignature`) against `public_key_b64` BEFORE committing it
/// to disk, and reports incremental download progress via `on_progress(downloaded, total)`.
pub async fn download_and_verify_update<F>(
    check: &UpdateCheckResult,
    public_key_b64: &str,
    dest_dir: &Path,
    on_progress: F,
) -> Result<UpdateDownloadResult, UpdateError>
where
    F: Fn(u64, u64) + Send + Sync,
{
    if public_key_b64.trim().is_empty() {
        return Err(UpdateError::MissingPublicKey);
    }
    let url = check
        .download_url
        .as_deref()
        .ok_or(UpdateError::NoUpdateAvailable)?;
    let parsed_url = validate_update_url(url)?;

    let ed_sig = check
        .ed_signature
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            UpdateError::InvalidKeyOrSignature("appcast enclosure missing sparkle:edSignature".into())
        })?;

    tokio::fs::create_dir_all(dest_dir).await?;

    let safe_version: String = check
        .latest_version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '_')
        .collect();
    let fallback_name = format!(
        "unisync-update-{}.bin",
        if safe_version.is_empty() {
            "latest"
        } else {
            safe_version.as_str()
        }
    );
    let file_name = parsed_url
        .path_segments()
        .and_then(|mut segs| segs.next_back())
        .filter(|s| {
            !s.is_empty()
                && !s.contains('/')
                && !s.contains('\\')
                && unisync_protocol::validate_relative_path(s).is_ok()
        })
        .map(|s| s.to_string())
        .unwrap_or(fallback_name);

    let part_path = dest_dir.join(format!(".unisync-update-{}.part", Uuid::now_v7()));
    let final_path = dest_dir.join(&file_name);

    let client = build_update_client(
        format!("UniSync/{} Sparkle/2.0", check.current_version),
        std::time::Duration::from_secs(600),
    )?;

    let mut resp = client
        .get(parsed_url)
        .send()
        .await
        .map_err(|e| UpdateError::Http(e.to_string()))?;

    if !resp.status().is_success() {
        return Err(UpdateError::Http(format!(
            "download returned HTTP {}",
            resp.status()
        )));
    }

    let total_expected = resp
        .content_length()
        .or(check.download_size_bytes)
        .unwrap_or(0);
    if total_expected > MAX_UPDATE_BYTES {
        return Err(UpdateError::Http(format!(
            "update download exceeds {} byte limit",
            MAX_UPDATE_BYTES
        )));
    }

    let mut file = tokio::fs::File::create(&part_path).await?;
    let mut downloaded = 0u64;

    let download_res: Result<(), UpdateError> = async {
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| UpdateError::Http(e.to_string()))?
        {
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            if downloaded > MAX_UPDATE_BYTES {
                return Err(UpdateError::Http(format!(
                    "update download exceeds {} byte limit",
                    MAX_UPDATE_BYTES
                )));
            }
            file.write_all(&chunk).await?;
            on_progress(downloaded, total_expected);
        }
        file.sync_all().await?;
        Ok(())
    }
    .await;

    drop(file);
    if let Err(e) = download_res {
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(e);
    }

    if let Some(expected_len) = check.download_size_bytes {
        if expected_len > 0 && downloaded != expected_len {
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(UpdateError::LengthMismatch {
                expected: expected_len,
                actual: downloaded,
            });
        }
    }

    // Mandatory Sparkle Ed25519 verification BEFORE committing file to its executable path!
    let verify_key = public_key_b64.to_string();
    let verify_sig = ed_sig.to_string();
    let verify_path = part_path.clone();
    let verify_res = tokio::task::spawn_blocking(move || {
        verify_sparkle_ed25519_file(&verify_key, &verify_sig, &verify_path)
    })
    .await
    .map_err(|e| UpdateError::Install(format!("verification task failed: {e}")))?;
    let sha256_hex = match verify_res {
        Ok(h) => h,
        Err(e) => {
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(e);
        }
    };

    if let Some(expected_sha) = check.sha256.as_deref().filter(|s| !s.trim().is_empty()) {
        if !sha256_hex.eq_ignore_ascii_case(expected_sha.trim()) {
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(UpdateError::Sha256Mismatch {
                expected: expected_sha.to_string(),
                actual: sha256_hex,
            });
        }
    }

    if final_path.exists() {
        let _ = tokio::fs::remove_file(&final_path).await;
    }
    tokio::fs::rename(&part_path, &final_path).await?;

    Ok(UpdateDownloadResult {
        version: check.latest_version.clone(),
        saved_path: final_path,
        size_bytes: downloaded,
        verified_ed25519: true,
        sha256_hex,
    })
}

/// Launches or stages a cryptographically verified update package for the host OS.
pub fn apply_verified_update(downloaded: &UpdateDownloadResult) -> Result<String, UpdateError> {
    if !downloaded.verified_ed25519 {
        return Err(UpdateError::SignatureInvalid);
    }
    let path = &downloaded.saved_path;
    #[allow(unused_variables)]
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    #[cfg(windows)]
    {
        if ext == "msi" {
            std::process::Command::new("msiexec")
                .arg("/i")
                .arg(path)
                .spawn()
                .map_err(|e| UpdateError::Install(e.to_string()))?;
            return Ok(format!(
                "Launched verified MSI installer for v{}",
                downloaded.version
            ));
        }
        if ext == "exe" {
            std::process::Command::new(path)
                .spawn()
                .map_err(|e| UpdateError::Install(e.to_string()))?;
            return Ok(format!(
                "Launched verified installer for v{}",
                downloaded.version
            ));
        }
        std::process::Command::new("explorer")
            .arg("/select,")
            .arg(path)
            .spawn()
            .map_err(|e| UpdateError::Install(e.to_string()))?;
        Ok(format!(
            "Verified v{} update saved to {}",
            downloaded.version,
            path.display()
        ))
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map_err(|e| UpdateError::Install(e.to_string()))?;
        Ok(format!(
            "Opened verified macOS update package for v{} ({})",
            downloaded.version,
            path.display()
        ))
    }

    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        if ext == "appimage" {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
            if let Ok(current_appimage) = std::env::var("APPIMAGE") {
                let target_path = PathBuf::from(&current_appimage);
                let backup = target_path.with_extension("AppImage.old");
                let _ = std::fs::remove_file(&backup);
                let _ = std::fs::rename(&target_path, &backup);
                std::fs::copy(path, &target_path)?;
                std::fs::set_permissions(&target_path, std::fs::Permissions::from_mode(0o755))?;
                return Ok(format!(
                    "Replaced AppImage with verified v{} — restart UniSync to finish updating",
                    downloaded.version
                ));
            }
        }
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
        Ok(format!(
            "Verified v{} package saved to {}",
            downloaded.version,
            path.display()
        ))
    }

    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = ext;
        Ok(format!(
            "Verified v{} package ready at {}",
            downloaded.version,
            path.display()
        ))
    }
}

// -----------------------------------------------------------------------------
// Lightweight Zero-Dependency XML Parsing Helpers for Sparkle RSS Appcast
// -----------------------------------------------------------------------------

fn find_tag_start(haystack: &str, tag: &str) -> Option<usize> {
    let needle = format!("<{tag}");
    let mut offset = 0;
    while let Some(pos) = haystack[offset..].find(&needle) {
        let abs = offset + pos;
        let next_idx = abs + needle.len();
        if let Some(ch) = haystack[next_idx..].chars().next() {
            if ch == '>' || ch.is_whitespace() || ch == '/' {
                return Some(abs);
            }
        }
        offset = next_idx;
    }
    None
}

fn extract_element_text(xml: &str, tag: &str) -> Option<String> {
    let start = find_tag_start(xml, tag)?;
    let rest = &xml[start..];
    let open_end = rest.find('>')?;
    if rest[..open_end].ends_with('/') {
        return None;
    }
    let body = &rest[open_end + 1..];
    let close_tag = format!("</{tag}>");
    let close_pos = body.find(&close_tag)?;
    let raw = body[..close_pos].trim();
    if let Some(inner) = raw
        .strip_prefix("<![CDATA[")
        .and_then(|s| s.strip_suffix("]]>"))
    {
        Some(inner.trim().to_string())
    } else {
        Some(xml_unescape(raw))
    }
}

fn extract_self_closing_or_open_attrs(xml: &str, tag: &str) -> Option<String> {
    let start = find_tag_start(xml, tag)?;
    let rest = &xml[start + tag.len() + 1..];
    let end = rest.find('>')?;
    Some(rest[..end].trim_end_matches('/').trim().to_string())
}

fn get_attr(attrs: &str, name: &str) -> Option<String> {
    let mut rest = attrs;
    while !rest.is_empty() {
        rest = rest.trim_start();
        let eq = rest.find('=')?;
        let key = rest[..eq].trim();
        rest = rest[eq + 1..].trim_start();
        let quote = rest.chars().next()?;
        if quote != '"' && quote != '\'' {
            return None;
        }
        rest = &rest[1..];
        let val_end = rest.find(quote)?;
        let val = &rest[..val_end];
        rest = &rest[val_end + 1..];
        if key == name {
            return Some(xml_unescape(val));
        }
    }
    None
}

fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn xml_unescape(input: &str) -> String {
    input
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn sparkle_ed25519_sign_verify_and_appcast_roundtrip() {
        let kp = generate_sparkle_keypair();
        assert_eq!(
            derive_sparkle_public_key(&kp.private_seed_b64).unwrap(),
            kp.public_key_b64
        );

        let payload = b"UniSync signed release binary payload v0.2.0";
        let sig = sign_update_bytes(&kp.private_seed_b64, payload).unwrap();
        verify_sparkle_ed25519_bytes(&kp.public_key_b64, &sig, payload).unwrap();

        // Tampered payload must be strictly rejected
        let mut tampered = payload.to_vec();
        tampered[0] ^= 0xFF;
        assert!(verify_sparkle_ed25519_bytes(&kp.public_key_b64, &sig, &tampered).is_err());

        // Multi-platform Sparkle 2.0 Appcast XML generation & parsing
        let items = vec![
            SparkleItem {
                title: "UniSync 0.2.0 (macOS)".into(),
                version: "200".into(),
                short_version: "0.2.0".into(),
                channel: None,
                minimum_system_version: Some("13.0".into()),
                pub_date: Some("Mon, 07 Dec 2026 12:00:00 +0000".into()),
                release_notes: Some("<h3>What's New</h3><ul><li>Unlimited file transfer</li></ul>".into()),
                enclosure: SparkleEnclosure {
                    url: "https://github.com/prabeshbhetwal/unisync/releases/download/v0.2.0/UniSync_0.2.0_aarch64.dmg".into(),
                    length: payload.len() as u64,
                    mime_type: "application/octet-stream".into(),
                    os: Some("macos".into()),
                    arch: Some("aarch64".into()),
                    ed_signature: Some(sig.clone()),
                    sha256: Some(hex::encode(Sha256::digest(payload))),
                },
            },
            SparkleItem {
                title: "UniSync 0.2.0 (Windows)".into(),
                version: "200".into(),
                short_version: "0.2.0".into(),
                channel: None,
                minimum_system_version: None,
                pub_date: Some("Mon, 07 Dec 2026 12:00:00 +0000".into()),
                release_notes: Some("Windows installer with Sparkle Appcast Ed25519 verification".into()),
                enclosure: SparkleEnclosure {
                    url: "https://github.com/prabeshbhetwal/unisync/releases/download/v0.2.0/UniSync_0.2.0_x64-setup.exe".into(),
                    length: payload.len() as u64,
                    mime_type: "application/octet-stream".into(),
                    os: Some("windows".into()),
                    arch: Some("x86_64".into()),
                    ed_signature: Some(sig.clone()),
                    sha256: Some(hex::encode(Sha256::digest(payload))),
                },
            },
            SparkleItem {
                title: "UniSync 0.2.0 (Android)".into(),
                version: "200".into(),
                short_version: "0.2.0".into(),
                channel: None,
                minimum_system_version: None,
                pub_date: None,
                release_notes: Some("Android arm64 APK".into()),
                enclosure: SparkleEnclosure {
                    url: "https://github.com/prabeshbhetwal/unisync/releases/download/v0.2.0/unisync-android.apk".into(),
                    length: payload.len() as u64,
                    mime_type: "application/vnd.android.package-archive".into(),
                    os: Some("android".into()),
                    arch: Some("arm64-v8a".into()),
                    ed_signature: Some(sig),
                    sha256: None,
                },
            },
        ];

        let xml = generate_sparkle_appcast_xml("UniSync Updates", DEFAULT_SPARKLE_FEED_URL, &items);
        let parsed = parse_sparkle_appcast(&xml).unwrap();
        assert_eq!(parsed.len(), 3);

        let win_best = select_best_update(&parsed, &UpdateTarget::for_platform("windows", "x86_64"), false)
            .expect("should match windows");
        assert_eq!(win_best.short_version, "0.2.0");
        assert!(win_best.enclosure.url.ends_with(".exe"));

        let android_best = select_best_update(&parsed, &UpdateTarget::for_platform("android", "arm64-v8a"), false)
            .expect("should match android");
        assert!(android_best.enclosure.url.ends_with(".apk"));

        assert!(is_newer_version("0.2.0", "0.1.0"));
        assert!(is_newer_version("0.10.0", "0.2.9"));
        assert!(is_newer_version("1.0.0", "1.0.0-beta.1"));
        assert!(!is_newer_version("0.1.0", "0.1.0"));
    }

    #[tokio::test]
    async fn e2e_sparkle_appcast_download_and_ed25519_verification_rejects_tampering() {
        let kp = generate_sparkle_keypair();
        let artifact = vec![0x42u8; 64 * 1024];
        let sig = sign_update_bytes(&kp.private_seed_b64, &artifact).unwrap();
        let sha = hex::encode(Sha256::digest(&artifact));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let item = SparkleItem {
            title: "UniSync 0.2.0".into(),
            version: "200".into(),
            short_version: "0.2.0".into(),
            channel: None,
            minimum_system_version: None,
            pub_date: None,
            release_notes: Some("Bug fixes and SendAnywhere file transfers".into()),
            enclosure: SparkleEnclosure {
                url: format!("http://{addr}/UniSync-0.2.0.bin"),
                length: artifact.len() as u64,
                mime_type: "application/octet-stream".into(),
                os: Some("windows".into()),
                arch: Some("x86_64".into()),
                ed_signature: Some(sig),
                sha256: Some(sha),
            },
        };
        let appcast_xml = generate_sparkle_appcast_xml(
            "UniSync Test Feed",
            &format!("http://{addr}/appcast.xml"),
            &[item],
        );

        let art_clone = artifact.clone();
        let xml_clone = appcast_xml.clone();
        let srv = tokio::spawn(async move {
            for _ in 0..3 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut req = [0u8; 1024];
                let n = sock.read(&mut req).await.unwrap_or(0);
                let req_str = String::from_utf8_lossy(&req[..n]);
                if req_str.starts_with("GET /appcast.xml") {
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        xml_clone.len(),
                        xml_clone
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                } else {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        art_clone.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    let _ = sock.write_all(&art_clone).await;
                }
            }
        });

        let feed_url = format!("http://{addr}/appcast.xml");
        let target = UpdateTarget::for_platform("windows", "x86_64");
        let check = check_sparkle_appcast(&feed_url, "0.1.0", &target, Some(&kp.public_key_b64))
            .await
            .unwrap();
        assert!(check.update_available);
        assert_eq!(check.latest_version, "0.2.0");

        let dir = tempdir().unwrap();
        let dl = download_and_verify_update(&check, &kp.public_key_b64, dir.path(), |_, _| {})
            .await
            .unwrap();
        assert!(dl.verified_ed25519);
        assert_eq!(std::fs::read(&dl.saved_path).unwrap(), artifact);

        // Wrong public key must fail closed and leave no final file behind!
        let wrong_kp = generate_sparkle_keypair();
        let dir2 = tempdir().unwrap();
        let err = download_and_verify_update(&check, &wrong_kp.public_key_b64, dir2.path(), |_, _| {})
            .await
            .unwrap_err();
        assert!(matches!(err, UpdateError::SignatureInvalid));
        assert!(std::fs::read_dir(dir2.path()).unwrap().next().is_none());

        srv.abort();
    }

    #[test]
    fn validate_update_url_rejects_host_prefix_bypasses_and_credentials() {
        assert!(validate_update_url("https://github.com/prabeshbhetwal/unisync/releases/latest/download/appcast.xml").is_ok());
        assert!(validate_update_url("http://127.0.0.1:8080/appcast.xml").is_ok());
        assert!(validate_update_url("http://localhost:8080/appcast.xml").is_ok());
        assert!(validate_update_url("http://[::1]:8080/appcast.xml").is_ok());

        for bad in [
            "http://localhost.evil.com/appcast.xml",
            "http://127.0.0.1.evil.com/appcast.xml",
            "http://example.com/appcast.xml",
            "https://user:pass@github.com/appcast.xml",
            "ftp://github.com/appcast.xml",
            "file:///tmp/appcast.xml",
        ] {
            assert!(
                validate_update_url(bad).is_err(),
                "expected update URL to be rejected: {bad}"
            );
        }

        // HTTPS -> loopback HTTP downgrade must be refused on redirect.
        let https_origin =
            reqwest::Url::parse("https://github.com/prabeshbhetwal/unisync/releases/appcast.xml")
                .unwrap();
        let http_loopback = reqwest::Url::parse("http://127.0.0.1:8080/evil.exe").unwrap();
        let https_mirror =
            reqwest::Url::parse("https://objects.githubusercontent.com/release.exe").unwrap();
        assert!(
            validate_update_redirect(std::slice::from_ref(&https_origin), &http_loopback).is_err()
        );
        assert!(
            validate_update_redirect(std::slice::from_ref(&https_origin), &https_mirror).is_ok()
        );
        assert!(
            validate_update_redirect(std::slice::from_ref(&http_loopback), &http_loopback).is_ok()
        );
    }
}
