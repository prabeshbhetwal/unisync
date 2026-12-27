//! Unified Sparkle 2.0 Appcast & Ed25519 self-update engine for UniSync.
//!
//! 100% compatible with Sparkle 2 (`https://sparkle-project.org`):
//! - Parses standard Sparkle 2.0 RSS `appcast.xml` feeds (`sparkle:version`,
//!   `sparkle:shortVersionString`, `sparkle:os`, `sparkle:edSignature`, `sparkle:channel`,
//!   `sparkle:minimumSystemVersion`, release notes `<description>`, and optional `unisync:arch`
//!   + `unisync:sha256` + `unisync:manifestSignature`).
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
    #[error("update is missing signed version and platform metadata")]
    UnsignedMetadata,
    #[error("invalid update metadata: {0}")]
    InvalidMetadata(&'static str),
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
        } else if cfg!(target_arch = "arm") && os == "android" {
            "armeabi-v7a"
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_signature: Option<String>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    signed_package: Option<SignedPackage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SignedPackage {
    version: String,
    build: String,
    os: String,
    arch: String,
    url: String,
    length: u64,
    sha256: String,
    minimum_system_version: Option<String>,
    signature: String,
}

impl SignedPackage {
    fn from_item(item: &SparkleItem) -> Result<Self, UpdateError> {
        let os = item
            .enclosure
            .os
            .as_deref()
            .ok_or(UpdateError::InvalidMetadata("missing operating system"))?;
        let arch = item
            .enclosure
            .arch
            .as_deref()
            .ok_or(UpdateError::InvalidMetadata("missing architecture"))?;
        let sha256 = item
            .enclosure
            .sha256
            .as_deref()
            .filter(|hash| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or(UpdateError::InvalidMetadata("missing or invalid SHA-256"))?;
        if item.enclosure.length == 0 || item.enclosure.length > MAX_UPDATE_BYTES {
            return Err(UpdateError::InvalidMetadata("invalid package length"));
        }
        if parse_semver(&item.short_version).is_none() {
            return Err(UpdateError::InvalidMetadata("invalid package version"));
        }
        Ok(Self {
            version: item.short_version.clone(),
            build: item.version.clone(),
            os: normalize_os(os),
            arch: normalize_arch(arch),
            url: item.enclosure.url.clone(),
            length: item.enclosure.length,
            sha256: sha256.to_ascii_lowercase(),
            minimum_system_version: item.minimum_system_version.clone(),
            signature: item
                .enclosure
                .manifest_signature
                .clone()
                .unwrap_or_default(),
        })
    }

    fn signing_bytes(&self) -> Vec<u8> {
        let mut bytes = b"UniSync update manifest v1\0".to_vec();
        serde_json::to_writer(
            &mut bytes,
            &(
                &self.version,
                &self.build,
                &self.os,
                &self.arch,
                &self.url,
                self.length,
                &self.sha256,
                &self.minimum_system_version,
            ),
        )
        .expect("writing an update manifest to memory");
        bytes
    }

    fn verify(&self, key: &str) -> Result<(), UpdateError> {
        if self.signature.is_empty() {
            return Err(UpdateError::UnsignedMetadata);
        }
        verify_sparkle_ed25519_bytes(key, &self.signature, &self.signing_bytes())
    }
}

/// Adds a UniSync metadata signature while preserving the Sparkle archive signature.
pub fn sign_sparkle_item_metadata(
    private_key: &str,
    item: &mut SparkleItem,
) -> Result<(), UpdateError> {
    let package = SignedPackage::from_item(item)?;
    item.enclosure.manifest_signature =
        Some(sign_update_bytes(private_key, &package.signing_bytes())?);
    Ok(())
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
            let manifest_signature = get_attr(&enc_attrs, "unisync:manifestSignature");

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
                    manifest_signature,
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
    xml.push_str(&format!(
        "    <title>{}</title>\n",
        xml_escape(channel_title)
    ));
    xml.push_str(&format!("    <link>{}</link>\n", xml_escape(channel_link)));
    xml.push_str(
        "    <description>Signed UniSync software updates (Sparkle 2.0 Appcast)</description>\n",
    );
    xml.push_str("    <language>en</language>\n");

    for item in items {
        xml.push_str("    <item>\n");
        xml.push_str(&format!(
            "      <title>{}</title>\n",
            xml_escape(&item.title)
        ));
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
        xml.push_str(&format!(
            " type=\"{}\"",
            xml_escape(&item.enclosure.mime_type)
        ));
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
        if let Some(signature) = &item.enclosure.manifest_signature {
            xml.push_str(&format!(
                " unisync:manifestSignature=\"{}\"",
                xml_escape(signature)
            ));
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
        .filter(|item| matches_update_target(item, &want_os, &want_arch, allow_prerelease))
        .max_by(|a, b| compare_versions(&a.short_version, &b.short_version))
}

fn matches_update_target(item: &SparkleItem, os: &str, arch: &str, allow_prerelease: bool) -> bool {
    let item_os = item
        .enclosure
        .os
        .as_deref()
        .map(normalize_os)
        .unwrap_or_else(|| "macos".into());
    let compatible_arch = item
        .enclosure
        .arch
        .as_deref()
        .map(normalize_arch)
        .is_none_or(|item_arch| item_arch == "universal" || item_arch == arch);
    let version = parse_semver(&item.short_version);
    item_os == os
        && compatible_arch
        && (allow_prerelease
            || (item.channel.is_none() && version.is_some_and(|version| version.pre.is_empty())))
}

/// Compares semantic/dotted versions (`0.2.0` > `0.1.9`, `1.0.0` > `1.0.0-beta.1`).
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    match (parse_semver(a), parse_semver(b)) {
        (Some(a), Some(b)) => a.cmp_precedence(&b),
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => Ordering::Equal,
    }
}

pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    parse_semver(current).is_some() && compare_versions(candidate, current).is_gt()
}

fn parse_semver(raw: &str) -> Option<semver::Version> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    semver::Version::parse(trimmed).ok().or_else(|| {
        let mut parts = trimmed.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next().map(str::parse).transpose().ok()?.unwrap_or(0);
        parts
            .next()
            .is_none()
            .then(|| semver::Version::new(major, minor, 0))
    })
}

fn system_version(target: &UpdateTarget) -> Option<String> {
    if target.os != UpdateTarget::current().os {
        return None;
    }
    let output = match target.os.as_str() {
        "macos" => std::process::Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output()
            .ok()?,
        "linux" => std::process::Command::new("uname")
            .arg("-r")
            .output()
            .ok()?,
        _ => return None,
    };
    if !output.status.success() {
        return None;
    }
    Some(
        String::from_utf8(output.stdout)
            .ok()?
            .trim()
            .split('-')
            .next()?
            .to_owned(),
    )
}

fn meets_minimum_system_version(minimum: Option<&str>, system: Option<&str>) -> bool {
    fn dotted(raw: &str) -> Option<Vec<u64>> {
        let mut parts: Vec<u64> = raw
            .trim()
            .split('.')
            .map(str::parse)
            .collect::<Result<_, _>>()
            .ok()?;
        while parts.last() == Some(&0) {
            parts.pop();
        }
        Some(parts)
    }

    minimum.is_none_or(|min| {
        dotted(min)
            .zip(system.and_then(dotted))
            .is_some_and(|(min, system)| system >= min)
    })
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
        "arm" | "armv7" | "armeabi-v7a" => "armeabi-v7a".to_string(),
        "x64" | "amd64" | "x86_64" => "x86_64".to_string(),
        "universal" | "all" | "any" => "universal".to_string(),
        other => other.to_string(),
    }
}

fn validate_update_url(url: &str) -> Result<reqwest::Url, UpdateError> {
    let parsed =
        reqwest::Url::parse(url.trim()).map_err(|_| UpdateError::InsecureUrl(url.to_string()))?;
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
        .redirect(reqwest::redirect::Policy::custom(
            |attempt| match validate_update_redirect(attempt.previous(), attempt.url()) {
                Ok(()) => attempt.follow(),
                Err(msg) => attempt.error(msg),
            },
        ))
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

    let os = normalize_os(&target.os);
    let arch = normalize_arch(&target.arch);
    let mut items = parse_sparkle_appcast(&xml)?;
    let system = items
        .iter()
        .any(|item| {
            item.minimum_system_version.is_some() && matches_update_target(item, &os, &arch, false)
        })
        .then(|| system_version(target))
        .flatten();
    items.retain(|item| {
        meets_minimum_system_version(item.minimum_system_version.as_deref(), system.as_deref())
    });

    let key = public_key_b64.filter(|key| !key.trim().is_empty());
    let key_ready = key.is_some();
    let best = select_best_update(&items, target, false);
    let mut trusted = None;
    let mut metadata_error = None;
    if let Some(key) = key {
        for item in items.iter().filter(|item| {
            matches_update_target(item, &os, &arch, false)
                && is_newer_version(&item.short_version, current_version)
        }) {
            let package = if item.enclosure.manifest_signature.is_none() {
                Err(UpdateError::UnsignedMetadata)
            } else {
                SignedPackage::from_item(item).and_then(|package| {
                    package.verify(key)?;
                    Ok(package)
                })
            };
            match package {
                Ok(package) => {
                    if trusted.as_ref().is_none_or(
                        |(previous, _): &(&SparkleItem, SignedPackage)| {
                            is_newer_version(&item.short_version, &previous.short_version)
                        },
                    ) {
                        trusted = Some((item, package));
                    }
                }
                Err(error) => metadata_error = Some(error),
            }
        }
        if trusted.is_none() {
            if let Some(error) = metadata_error {
                return Err(error);
            }
        }
    }
    let (best, signed_package) = match trusted {
        Some((item, package)) => (Some(item), Some(package)),
        None => (best, None),
    };

    let backend = match target.os.as_str() {
        "macos" => "Automatic updates (macOS)".to_string(),
        "windows" => "Automatic updates (Windows)".to_string(),
        "linux" => "Automatic updates (Linux)".to_string(),
        "android" => "Automatic updates (Android)".to_string(),
        "ios" => "Automatic updates (iOS)".to_string(),
        other => format!("Automatic updates ({other})"),
    };

    match best {
        Some(item) => {
            let update_available = signed_package.is_some();
            let plain_notes = item
                .release_notes
                .as_deref()
                .map(release_notes_to_plain_text)
                .filter(|s| !s.is_empty());
            Ok(UpdateCheckResult {
                current_version: current_version.to_string(),
                latest_version: item.short_version.clone(),
                update_available,
                feed_url: feed_url.to_string(),
                backend,
                signature_verification_ready: key_ready,
                release_notes: plain_notes,
                pub_date: item.pub_date.clone(),
                download_url: Some(item.enclosure.url.clone()),
                download_size_bytes: Some(item.enclosure.length),
                ed_signature: item.enclosure.ed_signature.clone(),
                sha256: item.enclosure.sha256.clone(),
                signed_package,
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
            signed_package: None,
        }),
    }
}

/// Downloads a package whose signed manifest matches the running platform and version.
pub async fn download_and_verify_update<F>(
    check: &UpdateCheckResult,
    public_key_b64: &str,
    dest_dir: &Path,
    on_progress: F,
) -> Result<UpdateDownloadResult, UpdateError>
where
    F: Fn(u64, u64) + Send + Sync,
{
    download_update_for_target(
        check,
        public_key_b64,
        dest_dir,
        &UpdateTarget::current(),
        env!("CARGO_PKG_VERSION"),
        on_progress,
    )
    .await
}

async fn download_update_for_target<F>(
    check: &UpdateCheckResult,
    public_key_b64: &str,
    dest_dir: &Path,
    target: &UpdateTarget,
    running_version: &str,
    on_progress: F,
) -> Result<UpdateDownloadResult, UpdateError>
where
    F: Fn(u64, u64) + Send + Sync,
{
    if public_key_b64.trim().is_empty() {
        return Err(UpdateError::MissingPublicKey);
    }
    let package = check.signed_package.as_ref().ok_or_else(|| {
        if check.update_available {
            UpdateError::UnsignedMetadata
        } else {
            UpdateError::NoUpdateAvailable
        }
    })?;
    package.verify(public_key_b64)?;
    if !is_newer_version(&package.version, running_version)
        || !is_newer_version(&package.version, &check.current_version)
    {
        return Err(UpdateError::InvalidMetadata(
            "update must be newer than the running version",
        ));
    }
    if package.os != normalize_os(&target.os)
        || (package.arch != "universal" && package.arch != normalize_arch(&target.arch))
    {
        return Err(UpdateError::InvalidMetadata(
            "update targets a different platform",
        ));
    }
    if package.minimum_system_version.is_some()
        && !meets_minimum_system_version(
            package.minimum_system_version.as_deref(),
            system_version(target).as_deref(),
        )
    {
        return Err(UpdateError::InvalidMetadata(
            "system version does not meet the update requirements",
        ));
    }
    if package.length == 0 || package.length > MAX_UPDATE_BYTES {
        return Err(UpdateError::InvalidMetadata("invalid package length"));
    }
    if check.latest_version != package.version
        || check.download_url.as_deref() != Some(package.url.as_str())
        || check.download_size_bytes != Some(package.length)
        || check
            .sha256
            .as_deref()
            .is_none_or(|hash| !hash.eq_ignore_ascii_case(&package.sha256))
    {
        return Err(UpdateError::InvalidMetadata(
            "appcast does not match the signed package",
        ));
    }
    let parsed_url = validate_update_url(&package.url)?;
    let file_name = parsed_url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .filter(|name| unisync_protocol::validate_relative_path(name).is_ok())
        .ok_or(UpdateError::InvalidMetadata(
            "missing or invalid package filename",
        ))?;

    tokio::fs::create_dir_all(dest_dir).await?;
    cleanup_stale_part_files(dest_dir).await;
    let final_path = dest_dir.join(file_name);
    if let Some(reused) = try_reuse_verified_update(&final_path, package).await {
        on_progress(reused.size_bytes, reused.size_bytes);
        return Ok(reused);
    }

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
    if let Some(actual) = resp.content_length() {
        if actual != package.length {
            return Err(UpdateError::LengthMismatch {
                expected: package.length,
                actual,
            });
        }
    }

    let (file, part_path) = tempfile::Builder::new()
        .prefix(".unisync-update-")
        .suffix(".part")
        .tempfile_in(dest_dir)?
        .into_parts();
    let mut file = tokio::fs::File::from_std(file);
    let mut downloaded = 0u64;
    let mut digest = Sha256::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| UpdateError::Http(e.to_string()))?
    {
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        if downloaded > package.length {
            return Err(UpdateError::LengthMismatch {
                expected: package.length,
                actual: downloaded,
            });
        }
        file.write_all(&chunk).await?;
        digest.update(&chunk);
        on_progress(downloaded, package.length);
    }
    if downloaded != package.length {
        return Err(UpdateError::LengthMismatch {
            expected: package.length,
            actual: downloaded,
        });
    }
    let sha256_hex = hex::encode(digest.finalize());
    if sha256_hex != package.sha256 {
        return Err(UpdateError::Sha256Mismatch {
            expected: package.sha256.clone(),
            actual: sha256_hex,
        });
    }
    file.sync_all().await?;
    drop(file);
    let saved_path = commit_verified_update_file(&part_path, &final_path).await?;
    Ok(UpdateDownloadResult {
        version: package.version.clone(),
        saved_path,
        size_bytes: downloaded,
        verified_ed25519: true,
        sha256_hex,
    })
}

async fn cleanup_stale_part_files(dest_dir: &Path) {
    let Ok(mut entries) = tokio::fs::read_dir(dest_dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(".unisync-update-")
            && name.ends_with(".part")
            && entry.metadata().await.is_ok_and(|meta| {
                meta.is_file()
                    && meta
                        .modified()
                        .ok()
                        .and_then(|modified| modified.elapsed().ok())
                        .is_some_and(|age| age.as_secs() > 24 * 60 * 60)
            })
        {
            let _ = tokio::fs::remove_file(entry.path()).await;
        }
    }
}

fn package_sha256(path: &Path, length: u64) -> Result<String, UpdateError> {
    use std::io::Read;

    let mut file = std::fs::File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() != length || length > MAX_UPDATE_BYTES {
        return Err(UpdateError::LengthMismatch {
            expected: length,
            actual: metadata.len(),
        });
    }
    let mut sha = Sha256::new();
    let mut buf = [0; 64 * 1024];
    let mut remaining = length;
    while remaining != 0 {
        let take = remaining.min(buf.len() as u64) as usize;
        file.read_exact(&mut buf[..take])?;
        sha.update(&buf[..take]);
        remaining -= take as u64;
    }
    if file.read(&mut [0; 1])? != 0 {
        return Err(UpdateError::InvalidMetadata(
            "package changed while verifying it",
        ));
    }
    Ok(hex::encode(sha.finalize()))
}

async fn try_reuse_verified_update(
    final_path: &Path,
    package: &SignedPackage,
) -> Option<UpdateDownloadResult> {
    let verify_path = final_path.to_path_buf();
    let length = package.length;
    let sha256_hex = tokio::task::spawn_blocking(move || package_sha256(&verify_path, length))
        .await
        .ok()?
        .ok()?;
    if sha256_hex != package.sha256 {
        return None;
    }
    Some(UpdateDownloadResult {
        version: package.version.clone(),
        saved_path: final_path.to_path_buf(),
        size_bytes: length,
        verified_ed25519: true,
        sha256_hex,
    })
}

fn is_retryable_replace_error(err: &std::io::Error) -> bool {
    #[cfg(windows)]
    {
        err.kind() == std::io::ErrorKind::PermissionDenied
            || matches!(err.raw_os_error(), Some(5 | 32 | 33))
    }
    #[cfg(not(windows))]
    {
        let _ = err;
        false
    }
}

fn unique_fallback_update_path(final_path: &Path) -> PathBuf {
    let short_id = Uuid::now_v7().simple().to_string();
    let suffix = &short_id[..8];
    let stem = final_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("unisync-update");
    let file_name = match final_path.extension().and_then(|s| s.to_str()) {
        Some(ext) if !ext.is_empty() => format!("{stem}-{suffix}.{ext}"),
        _ => format!("{stem}-{suffix}"),
    };
    final_path.with_file_name(file_name)
}

async fn commit_verified_update_file(
    part_path: &Path,
    final_path: &Path,
) -> Result<PathBuf, std::io::Error> {
    const REPLACE_BACKOFF_MS: [u64; 5] = [0, 100, 250, 500, 1_000];
    let mut last_err: Option<std::io::Error> = None;

    for delay_ms in REPLACE_BACKOFF_MS {
        if delay_ms > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
        }
        if final_path.exists() {
            if let Err(err) = tokio::fs::remove_file(final_path).await {
                if err.kind() != std::io::ErrorKind::NotFound {
                    if is_retryable_replace_error(&err) {
                        last_err = Some(err);
                        continue;
                    }
                    return Err(err);
                }
            }
        }
        match tokio::fs::rename(part_path, final_path).await {
            Ok(()) => return Ok(final_path.to_path_buf()),
            Err(err) if is_retryable_replace_error(&err) => {
                last_err = Some(err);
            }
            Err(err) => return Err(err),
        }
    }

    // On Windows, if the canonical target filename is still held open (e.g. a previous installer
    // instance or antivirus scanner), commit the verified bytes to a sibling filename preserving
    // the exact installer extension (`.exe` / `.msi`) instead of failing with Access Denied.
    let alt_path = unique_fallback_update_path(final_path);
    for delay_ms in [0u64, 150, 400] {
        if delay_ms > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
        }
        match tokio::fs::rename(part_path, &alt_path).await {
            Ok(()) => return Ok(alt_path),
            Err(err) if is_retryable_replace_error(&err) => {
                last_err = Some(err);
            }
            Err(err) => return Err(err),
        }
    }

    // Final fallback when a real-time AV scanner holds a read-only handle on `part_path` without
    // FILE_SHARE_DELETE: copying only needs read access on `part_path`.
    if tokio::fs::copy(part_path, &alt_path).await.is_ok() {
        let _ = tokio::fs::remove_file(part_path).await;
        return Ok(alt_path);
    }

    Err(last_err.unwrap_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "failed to commit verified update file",
        )
    }))
}

/// Launches or stages a cryptographically verified update package for the host OS.
pub fn apply_verified_update(downloaded: &UpdateDownloadResult) -> Result<String, UpdateError> {
    if !downloaded.verified_ed25519 {
        return Err(UpdateError::SignatureInvalid);
    }
    let path = &downloaded.saved_path;
    if !is_newer_version(&downloaded.version, env!("CARGO_PKG_VERSION")) {
        return Err(UpdateError::InvalidMetadata(
            "update must be newer than the running version",
        ));
    }
    let actual = package_sha256(path, downloaded.size_bytes)?;
    if actual != downloaded.sha256_hex {
        return Err(UpdateError::Sha256Mismatch {
            expected: downloaded.sha256_hex.clone(),
            actual,
        });
    }
    #[allow(unused_variables)]
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    #[cfg(windows)]
    {
        let clean_path = strip_windows_verbatim_prefix(path);
        let work_dir = clean_path.parent().map(Path::as_os_str);
        if ext == "msi" {
            let params = format!("/i \"{}\"", clean_path.display());
            windows_shell_execute(
                std::ffi::OsStr::new("msiexec.exe"),
                Some(std::ffi::OsStr::new(&params)),
                work_dir,
            )?;
            return Ok(format!(
                "Launched verified MSI installer for v{}",
                downloaded.version
            ));
        }
        if ext == "exe" {
            windows_shell_execute(clean_path.as_os_str(), None, work_dir)?;
            return Ok(format!(
                "Launched verified installer for v{}",
                downloaded.version
            ));
        }
        std::process::Command::new("explorer")
            .arg("/select,")
            .arg(&clean_path)
            .spawn()
            .map_err(|e| UpdateError::Install(e.to_string()))?;
        Ok(format!(
            "Verified v{} update saved to {}",
            downloaded.version,
            clean_path.display()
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
            if let Ok(current_appimage) = std::env::var("APPIMAGE") {
                let target_path = Path::new(&current_appimage);
                let directory = target_path
                    .parent()
                    .filter(|dir| target_path.is_absolute() && dir.is_dir())
                    .ok_or_else(|| UpdateError::Install("invalid running AppImage path".into()))?;
                let mut staged = tempfile::NamedTempFile::new_in(directory)?;
                std::io::copy(&mut std::fs::File::open(path)?, staged.as_file_mut())?;
                let actual = package_sha256(staged.path(), downloaded.size_bytes)?;
                if actual != downloaded.sha256_hex {
                    return Err(UpdateError::Sha256Mismatch {
                        expected: downloaded.sha256_hex.clone(),
                        actual,
                    });
                }
                staged
                    .as_file()
                    .set_permissions(std::fs::Permissions::from_mode(0o755))?;
                staged.as_file().sync_all()?;
                staged.persist(target_path).map_err(|error| error.error)?;
                return Ok(format!(
                    "Replaced AppImage with verified v{} — restart UniSync to finish updating",
                    downloaded.version
                ));
            }
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
        }
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map_err(|e| UpdateError::Install(e.to_string()))?;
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

#[cfg(windows)]
fn strip_windows_verbatim_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        if !stripped.to_ascii_lowercase().starts_with(r"unc\") && stripped.len() < 260 {
            return PathBuf::from(stripped);
        }
    }
    path.to_path_buf()
}

#[cfg(windows)]
fn windows_shell_execute(
    file: &std::ffi::OsStr,
    params: Option<&std::ffi::OsStr>,
    work_dir: Option<&std::ffi::OsStr>,
) -> Result<(), UpdateError> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    fn to_wide_nul(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    let verb = to_wide_nul(std::ffi::OsStr::new("open"));
    let file_w = to_wide_nul(file);
    let params_w = params.map(to_wide_nul);
    let dir_w = work_dir.map(to_wide_nul);

    let com_hr = unsafe {
        CoInitializeEx(
            std::ptr::null_mut(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        )
    };
    let hinst = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file_w.as_ptr(),
            params_w.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
            dir_w.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
            SW_SHOWNORMAL,
        )
    };
    if com_hr >= 0 {
        unsafe { CoUninitialize() };
    }

    let code = hinst as isize;
    if code <= 32 {
        let reason = match code {
            2 => "installer file was not found".to_string(),
            3 => "installer folder was not found".to_string(),
            5 => "Windows denied permission to launch the installer (check antivirus or Controlled Folder Access)".to_string(),
            31 => "no Windows installer handler is registered for this file".to_string(),
            other => format!("Windows could not launch the installer (ShellExecute error {other})"),
        };
        return Err(UpdateError::Install(reason));
    }
    Ok(())
}

// -----------------------------------------------------------------------------
// Changelog Extraction & Sparkle 2 HTML Release Notes Rendering
// -----------------------------------------------------------------------------

/// Formats a UNIX timestamp (seconds since 1970-01-01T00:00:00Z) as an RFC 2822 UTC date
/// string suitable for RSS `<pubDate>` in Sparkle 2 `appcast.xml`.
pub fn format_rfc2822_utc(unix_secs: u64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let days_since_epoch = (unix_secs / 86_400) as i64;
    let secs_of_day = unix_secs % 86_400;
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;
    let dow = DAYS[(days_since_epoch.rem_euclid(7)) as usize];

    // Howard Hinnant civil-from-days algorithm (UTC).
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);

    format!(
        "{dow}, {day:02} {} {year:04} {hour:02}:{minute:02}:{second:02} +0000",
        MONTHS[(month - 1) as usize]
    )
}

/// Formats the current UTC wall-clock time as an RFC 2822 `<pubDate>` string.
pub fn format_rfc2822_utc_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format_rfc2822_utc(secs)
}

/// Extracts the Markdown body for a specific release version from a Keep-a-Changelog
/// `CHANGELOG.md` document (matching headings like `## [0.5.1] - 2026-12-11`, `## [v0.5.1]`,
/// or `## 0.5.1`). Returns `None` if the version heading is missing or its body has no content.
pub fn extract_changelog_section(changelog_md: &str, version: &str) -> Option<String> {
    let target = version.trim().trim_start_matches(['v', 'V']);
    if target.is_empty() {
        return None;
    }

    let mut capturing = false;
    let mut lines = Vec::new();
    for raw_line in changelog_md.lines() {
        let trimmed = raw_line.trim();
        if let Some(heading) = trimmed.strip_prefix("## ") {
            if capturing {
                break;
            }
            let token = heading
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_matches(|c| c == '[' || c == ']')
                .trim_start_matches(['v', 'V']);
            if token.eq_ignore_ascii_case(target) {
                capturing = true;
            }
            continue;
        }
        if capturing {
            lines.push(raw_line);
        }
    }

    if !capturing {
        return None;
    }

    let body = lines.join("\n").trim().to_string();
    let has_meaningful_line = body.lines().any(|l| {
        let t = l.trim();
        !t.is_empty() && !t.starts_with('#')
    });
    if body.is_empty() || !has_meaningful_line {
        return None;
    }
    Some(body)
}

fn format_inline_markdown_html(input: &str) -> String {
    let escaped = xml_escape(input);
    let mut out = String::with_capacity(escaped.len() + 16);
    let chars: Vec<char> = escaped.chars().collect();
    let mut i = 0;
    let mut in_code = false;
    let mut in_bold = false;

    while i < chars.len() {
        if chars[i] == '`' {
            if in_code {
                out.push_str("</code>");
            } else {
                out.push_str("<code>");
            }
            in_code = !in_code;
            i += 1;
            continue;
        }
        if !in_code && i + 1 < chars.len() && chars[i] == '*' && chars[i + 1] == '*' {
            if in_bold {
                out.push_str("</strong>");
            } else {
                out.push_str("<strong>");
            }
            in_bold = !in_bold;
            i += 2;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    if in_code {
        out.push_str("</code>");
    }
    if in_bold {
        out.push_str("</strong>");
    }
    out
}

/// Renders Markdown release notes into self-contained, Light/Dark-aware HTML suitable for
/// Sparkle 2's native macOS release notes WebView inside `<description><![CDATA[...]]></description>`.
pub fn render_sparkle_release_notes_html(version: &str, markdown_notes: &str) -> String {
    let clean_ver = version.trim().trim_start_matches(['v', 'V']);
    let mut body = String::new();
    let mut in_list = false;

    for raw_line in markdown_notes.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            if in_list {
                body.push_str("</ul>\n");
                in_list = false;
            }
            continue;
        }

        if let Some(h3) = line.strip_prefix("### ") {
            if in_list {
                body.push_str("</ul>\n");
                in_list = false;
            }
            body.push_str(&format!(
                "<h3>{}</h3>\n",
                format_inline_markdown_html(h3.trim())
            ));
        } else if let Some(h2) = line.strip_prefix("## ") {
            if in_list {
                body.push_str("</ul>\n");
                in_list = false;
            }
            body.push_str(&format!(
                "<h2>{}</h2>\n",
                format_inline_markdown_html(h2.trim())
            ));
        } else if let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            if !in_list {
                body.push_str("<ul>\n");
                in_list = true;
            }
            body.push_str(&format!(
                "  <li>{}</li>\n",
                format_inline_markdown_html(item.trim())
            ));
        } else {
            if in_list {
                body.push_str("</ul>\n");
                in_list = false;
            }
            body.push_str(&format!("<p>{}</p>\n", format_inline_markdown_html(line)));
        }
    }
    if in_list {
        body.push_str("</ul>\n");
    }

    format!(
        "<!doctype html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n<style>\n\
:root {{ color-scheme: light dark; }}\n\
body {{ font-family: -apple-system, BlinkMacSystemFont, \"Segoe UI\", Roboto, sans-serif; font-size: 13px; line-height: 1.5; margin: 0; padding: 14px 16px; color: #1c1e24; }}\n\
h1 {{ font-size: 16px; font-weight: 600; margin: 0 0 10px; }}\n\
h2, h3 {{ font-size: 12px; font-weight: 700; text-transform: uppercase; letter-spacing: 0.04em; color: #4f46e5; margin: 14px 0 6px; }}\n\
ul {{ margin: 0 0 8px; padding-left: 18px; }}\n\
li {{ margin: 4px 0; }}\n\
p {{ margin: 6px 0; }}\n\
code {{ font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 12px; padding: 1px 4px; border-radius: 4px; background: rgba(127,127,127,0.14); }}\n\
@media (prefers-color-scheme: dark) {{ body {{ color: #eceef2; }} h2, h3 {{ color: #818cf8; }} }}\n\
</style>\n</head>\n<body>\n<h1>What&apos;s New in UniSync {ver}</h1>\n{body}</body>\n</html>",
        ver = xml_escape(clean_ver),
    )
}

/// Converts HTML Sparkle release notes into clean, readable plain text for non-WebView
/// update UIs (Windows, Linux, Android, iOS, CLI), while leaving plain-text notes intact.
pub fn release_notes_to_plain_text(raw: &str) -> String {
    let trimmed = raw.trim();
    if !trimmed.contains('<') {
        return trimmed.to_string();
    }

    // Drop <head>...</head> and <style>...</style> blocks completely.
    let mut cleaned = strip_html_block(trimmed, "style");
    cleaned = strip_html_block(&cleaned, "head");
    cleaned = strip_html_block(&cleaned, "script");

    // Convert structural HTML tags into line breaks and bullet markers before stripping tags.
    for (needle, repl) in [
        ("</h1>", "\n\n"),
        ("<h2>", "\n\n"),
        ("</h2>", "\n"),
        ("<h3>", "\n\n"),
        ("</h3>", "\n"),
        ("</p>", "\n"),
        ("<br>", "\n"),
        ("<br/>", "\n"),
        ("<br />", "\n"),
        ("<li>", "• "),
        ("</li>", "\n"),
        ("</ul>", "\n"),
        ("</ol>", "\n"),
    ] {
        cleaned = replace_ascii_case_insensitive(&cleaned, needle, repl);
    }

    let mut stripped = String::with_capacity(cleaned.len());
    let mut in_tag = false;
    for ch in cleaned.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => stripped.push(ch),
            _ => {}
        }
    }

    let unescaped = xml_unescape(&stripped).replace("&nbsp;", " ");
    let mut out_lines: Vec<String> = Vec::new();
    let mut prev_blank = true;
    for line in unescaped.lines() {
        let t = line.trim();
        if t.is_empty() {
            if !prev_blank {
                out_lines.push(String::new());
                prev_blank = true;
            }
        } else {
            out_lines.push(t.to_string());
            prev_blank = false;
        }
    }
    while out_lines.last().is_some_and(|l| l.is_empty()) {
        out_lines.pop();
    }
    out_lines.join("\n")
}

fn strip_html_block(input: &str, tag: &str) -> String {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut rest = input;
    let mut out = String::with_capacity(input.len());
    while let Some(start) = find_ascii_case_insensitive(rest, &open) {
        out.push_str(&rest[..start]);
        let after = &rest[start + open.len()..];
        if let Some(end) = find_ascii_case_insensitive(after, &close) {
            rest = &after[end + close.len()..];
        } else {
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

fn find_ascii_case_insensitive(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.to_ascii_lowercase();
    let n = needle.to_ascii_lowercase();
    h.find(&n)
}

fn replace_ascii_case_insensitive(input: &str, needle: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = find_ascii_case_insensitive(rest, needle) {
        out.push_str(&rest[..pos]);
        out.push_str(replacement);
        rest = &rest[pos + needle.len()..];
    }
    out.push_str(rest);
    out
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
        .replace("&#39;", "'")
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
                    manifest_signature: None,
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
                    manifest_signature: None,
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
                    manifest_signature: None,
                },
            },
        ];

        let xml = generate_sparkle_appcast_xml("UniSync Updates", DEFAULT_SPARKLE_FEED_URL, &items);
        let parsed = parse_sparkle_appcast(&xml).unwrap();
        assert_eq!(parsed.len(), 3);

        let win_best = select_best_update(
            &parsed,
            &UpdateTarget::for_platform("windows", "x86_64"),
            false,
        )
        .expect("should match windows");
        assert_eq!(win_best.short_version, "0.2.0");
        assert!(win_best.enclosure.url.ends_with(".exe"));

        let android_best = select_best_update(
            &parsed,
            &UpdateTarget::for_platform("android", "arm64-v8a"),
            false,
        )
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

        let mut item = SparkleItem {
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
                manifest_signature: None,
            },
        };
        sign_sparkle_item_metadata(&kp.private_seed_b64, &mut item).unwrap();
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
        let dl = download_update_for_target(
            &check,
            &kp.public_key_b64,
            dir.path(),
            &target,
            "0.1.0",
            |_, _| {},
        )
        .await
        .unwrap();
        assert!(dl.verified_ed25519);
        assert_eq!(std::fs::read(&dl.saved_path).unwrap(), artifact);

        // Wrong public key must fail closed and leave no final file behind!
        let wrong_kp = generate_sparkle_keypair();
        let dir2 = tempdir().unwrap();
        let err = download_update_for_target(
            &check,
            &wrong_kp.public_key_b64,
            dir2.path(),
            &target,
            "0.1.0",
            |_, _| {},
        )
        .await
        .unwrap_err();
        assert!(matches!(err, UpdateError::SignatureInvalid));
        assert!(std::fs::read_dir(dir2.path()).unwrap().next().is_none());

        let err = download_update_for_target(
            &check,
            &kp.public_key_b64,
            dir.path(),
            &target,
            "0.3.0",
            |_, _| {},
        )
        .await
        .unwrap_err();
        assert!(matches!(err, UpdateError::InvalidMetadata(_)));
        let other_target = UpdateTarget::for_platform("linux", "x86_64");
        let err = download_update_for_target(
            &check,
            &kp.public_key_b64,
            dir.path(),
            &other_target,
            "0.1.0",
            |_, _| {},
        )
        .await
        .unwrap_err();
        assert!(matches!(err, UpdateError::InvalidMetadata(_)));
        let mut altered = check;
        altered.signed_package.as_mut().unwrap().version = "0.3.0".into();
        let err = download_update_for_target(
            &altered,
            &kp.public_key_b64,
            dir.path(),
            &target,
            "0.2.0",
            |_, _| {},
        )
        .await
        .unwrap_err();
        assert!(matches!(err, UpdateError::SignatureInvalid));

        srv.abort();
    }

    #[test]
    fn validate_update_url_rejects_host_prefix_bypasses_and_credentials() {
        assert!(validate_update_url(
            "https://github.com/prabeshbhetwal/unisync/releases/latest/download/appcast.xml"
        )
        .is_ok());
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

    #[test]
    fn changelog_extraction_and_sparkle_html_roundtrip() {
        let md = r#"# Changelog

## [Unreleased]

### Added
- Future item

## [0.5.1] - 2026-12-11

### Added
- Re-copied clips jump back to **top** of history.
- Live device renames across `Circle` <devices>.

### Fixed
- Alignment polish.

## [0.5.0] - 2026-12-10

### Added
- Initial hardening.
"#;

        let section = extract_changelog_section(md, "v0.5.1").expect("should extract 0.5.1");
        assert!(section.contains("### Added"));
        assert!(section.contains("Re-copied clips"));
        assert!(!section.contains("Future item"));
        assert!(!section.contains("Initial hardening"));

        assert!(extract_changelog_section(md, "9.9.9").is_none());
        assert!(extract_changelog_section("## [1.0.0]\n\n### Added\n", "1.0.0").is_none());

        let html = render_sparkle_release_notes_html("0.5.1", &section);
        assert!(html.contains("<h1>What&apos;s New in UniSync 0.5.1</h1>"));
        assert!(html.contains("<h3>Added</h3>"));
        assert!(html.contains("<strong>top</strong>"));
        assert!(html.contains("<code>Circle</code> &lt;devices&gt;."));
        assert!(html.contains("prefers-color-scheme: dark"));

        let plain = release_notes_to_plain_text(&html);
        assert!(!plain.contains("<style"));
        assert!(!plain.contains("color-scheme"));
        assert!(plain.contains("What's New in UniSync 0.5.1"));
        assert!(plain.contains("Added"));
        assert!(plain.contains("• Re-copied clips jump back to top of history."));
        assert!(plain.contains("• Live device renames across Circle <devices>."));
        assert!(plain.contains("Fixed"));
        assert!(plain.contains("• Alignment polish."));

        // Plain-text notes pass through unchanged.
        assert_eq!(release_notes_to_plain_text("Bug fixes"), "Bug fixes");
        assert_eq!(format_rfc2822_utc(0), "Thu, 01 Jan 1970 00:00:00 +0000");
        assert_eq!(
            format_rfc2822_utc(1_796_644_800),
            "Mon, 07 Dec 2026 12:00:00 +0000"
        );
    }

    #[test]
    fn android_universal_apk_matches_all_abis_and_download_serializes_saved_path() {
        let item = SparkleItem {
            title: "UniSync 0.5.2 (android universal)".into(),
            version: "0.5.2".into(),
            short_version: "0.5.2".into(),
            channel: None,
            minimum_system_version: None,
            pub_date: None,
            release_notes: None,
            enclosure: SparkleEnclosure {
                url: "https://github.com/prabeshbhetwal/unisync/releases/download/v0.5.2/UniSync-0.5.2-android.apk".into(),
                length: 1234,
                mime_type: "application/vnd.android.package-archive".into(),
                os: Some("android".into()),
                arch: Some("universal".into()),
                ed_signature: Some("sig".into()),
                sha256: Some("abc".into()),
                manifest_signature: None,
            },
        };
        for arch in ["arm64-v8a", "armeabi-v7a", "arm", "x86_64"] {
            let target = UpdateTarget::for_platform("android", arch);
            let picked = select_best_update(std::slice::from_ref(&item), &target, false);
            assert!(picked.is_some(), "universal APK must match android/{arch}");
        }

        let dl = UpdateDownloadResult {
            version: "0.5.2".into(),
            saved_path: PathBuf::from("/cache/updates/UniSync-0.5.2-android.apk"),
            size_bytes: 1234,
            verified_ed25519: true,
            sha256_hex: "abc".into(),
        };
        let json = serde_json::to_value(&dl).unwrap();
        assert_eq!(
            json.get("saved_path").and_then(|v| v.as_str()),
            Some("/cache/updates/UniSync-0.5.2-android.apk")
        );
    }

    #[tokio::test]
    async fn download_reuses_verified_cached_installer_and_cleans_stale_parts() {
        let kp = generate_sparkle_keypair();
        let artifact = vec![0x5Au8; 16 * 1024];
        let sig = sign_update_bytes(&kp.private_seed_b64, &artifact).unwrap();
        let sha = hex::encode(Sha256::digest(&artifact));

        let dir = tempdir().unwrap();
        let cached_path = dir.path().join("UniSync_0.5.3_x64-setup.exe");
        let stale_part = dir.path().join(".unisync-update-stale-test.part");
        let fresh_part = dir.path().join(".unisync-update-fresh-test.part");
        std::fs::write(&cached_path, &artifact).unwrap();
        std::fs::write(&stale_part, b"aborted partial").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&stale_part)
            .unwrap()
            .set_modified(
                std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 24 * 60 * 60),
            )
            .unwrap();
        std::fs::write(&fresh_part, b"active partial").unwrap();

        // Point download_url at an unreachable loopback port to prove no network fetch occurs.
        let url = "http://127.0.0.1:1/UniSync_0.5.3_x64-setup.exe";
        let mut package = SignedPackage {
            version: "0.5.3".into(),
            build: "503".into(),
            os: "windows".into(),
            arch: "x86_64".into(),
            length: artifact.len() as u64,
            sha256: sha.clone(),
            url: url.into(),
            minimum_system_version: None,
            signature: String::new(),
        };
        package.signature =
            sign_update_bytes(&kp.private_seed_b64, &package.signing_bytes()).unwrap();
        let check = UpdateCheckResult {
            current_version: "0.5.2".into(),
            latest_version: "0.5.3".into(),
            update_available: true,
            feed_url: "http://127.0.0.1:1/appcast.xml".into(),
            backend: "Automatic updates (Windows)".into(),
            signature_verification_ready: true,
            release_notes: None,
            pub_date: None,
            download_url: Some(url.into()),
            download_size_bytes: Some(artifact.len() as u64),
            ed_signature: Some(sig),
            sha256: Some(sha.clone()),
            signed_package: Some(package),
        };

        let progress = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let p_clone = progress.clone();
        let target = UpdateTarget::for_platform("windows", "x86_64");
        let res = download_update_for_target(
            &check,
            &kp.public_key_b64,
            dir.path(),
            &target,
            "0.5.2",
            move |done, _| {
                p_clone.store(done, std::sync::atomic::Ordering::Relaxed);
            },
        )
        .await
        .expect("should reuse already-verified cached installer");

        assert_eq!(res.saved_path, cached_path);
        assert!(res.verified_ed25519);
        assert_eq!(res.sha256_hex, sha);
        assert_eq!(
            progress.load(std::sync::atomic::Ordering::Relaxed),
            artifact.len() as u64
        );
        assert!(
            !stale_part.exists(),
            "stale .unisync-update-*.part files must be cleaned up"
        );
        assert!(fresh_part.exists());
    }

    #[test]
    fn unique_fallback_update_path_preserves_installer_extension() {
        let exe = PathBuf::from("updates/UniSync_0.5.2_x64-setup.exe");
        let alt = unique_fallback_update_path(&exe);
        assert_eq!(alt.parent(), exe.parent());
        assert_eq!(alt.extension().and_then(|s| s.to_str()), Some("exe"));
        assert!(alt
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap()
            .starts_with("UniSync_0.5.2_x64-setup-"));
        assert_ne!(alt, exe);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn commit_verified_update_falls_back_when_target_is_locked_on_windows() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = tempdir().unwrap();
        let final_path = dir.path().join("UniSync_0.5.2_x64-setup.exe");
        let part_path = dir.path().join(".unisync-update-locked-test.part");
        std::fs::write(&final_path, b"old running installer").unwrap();
        std::fs::write(&part_path, b"fresh verified installer bytes").unwrap();

        // Hold `final_path` open with FILE_SHARE_READ only (no FILE_SHARE_DELETE), matching how
        // Windows holds a running .exe or Defender scan handle.
        let _lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&final_path)
            .unwrap();

        let committed = commit_verified_update_file(&part_path, &final_path)
            .await
            .expect("commit must fall back instead of failing with Access Denied");
        assert_ne!(committed, final_path);
        assert_eq!(committed.extension().and_then(|s| s.to_str()), Some("exe"));
        assert_eq!(
            std::fs::read(&committed).unwrap(),
            b"fresh verified installer bytes"
        );
        assert!(!part_path.exists(), "committed .part file must not leak");
    }
}
