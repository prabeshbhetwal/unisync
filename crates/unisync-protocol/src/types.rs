use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
pub enum ReplicaDeclineReason {
    Scope,
    Evicted,
    Invalid,
}

/// Stable 128-bit device identifier derived from `BLAKE3(ed25519_public_key)[0..16]`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DeviceId(pub [u8; 16]);

impl DeviceId {
    pub fn from_ed25519_pub(pub_key: &[u8; 32]) -> Self {
        let hash = blake3::hash(pub_key);
        let mut out = [0u8; 16];
        out.copy_from_slice(&hash.as_bytes()[..16]);
        Self(out)
    }

    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    pub fn from_hex(s: &str) -> Result<Self, hex::FromHexError> {
        let bytes = hex::decode(s)?;
        if bytes.len() != 16 {
            return Err(hex::FromHexError::InvalidStringLength);
        }
        let mut arr = [0u8; 16];
        arr.copy_from_slice(&bytes);
        Ok(Self(arr))
    }
}

impl fmt::Debug for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DeviceId({})", self.to_hex())
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

/// Stable 128-bit Signed Device Circle identifier.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CircleId(pub [u8; 16]);

impl CircleId {
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    pub fn from_hex(s: &str) -> Result<Self, hex::FromHexError> {
        let bytes = hex::decode(s)?;
        if bytes.len() != 16 {
            return Err(hex::FromHexError::InvalidStringLength);
        }
        let mut arr = [0u8; 16];
        arr.copy_from_slice(&bytes);
        Ok(Self(arr))
    }
}

impl fmt::Debug for CircleId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CircleId({})", self.to_hex())
    }
}

impl fmt::Display for CircleId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

/// Operating system / runtime family of a peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum PlatformKind {
    MacOs = 0,
    Windows = 1,
    Linux = 2,
    Android = 3,
    Ios = 4,
    Browser = 5,
    Headless = 6,
}

impl PlatformKind {
    pub fn is_apple(&self) -> bool {
        matches!(self, Self::MacOs | Self::Ios)
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::MacOs => "macOS",
            Self::Windows => "Windows",
            Self::Linux => "Linux",
            Self::Android => "Android",
            Self::Ios => "iOS",
            Self::Browser => "Browser",
            Self::Headless => "Headless",
        }
    }
}

/// Ordered 4-tier transport preference (lower discriminant = faster / more direct).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum TransportTier {
    /// Physical local Wi-Fi / Ethernet via mDNS.
    Lan = 0,
    /// Mesh VPN interfaces (Tailscale 100.64.0.0/10, WireGuard, ZeroTier).
    MeshVpn = 1,
    /// Direct internet P2P via iroh QUIC hole-punching + public relay fallback.
    P2pIroh = 2,
    /// Optional user-self-hosted zero-knowledge encrypted offline mailbox relay.
    OfflineRelay = 3,
}

/// Reachable IP endpoint for a peer (LAN or Mesh VPN).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EndpointAddr {
    pub ip: String,
    pub port: u16,
    pub prefix_len: u8,
    pub tier: TransportTier,
    pub interface_name: Option<String>,
    /// Populated locally on observation; never trusted from untrusted wire payloads.
    pub last_seen_ms: u64,
}

/// Canonical 7-type clipboard classification (matches ARCHITECTURE.md §4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum PasteType {
    Text = 0,
    Url = 1,
    Html = 2,
    File = 3,
    Image = 4,
    Rtf = 5,
    Color = 6,
}

impl PasteType {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Text),
            1 => Some(Self::Url),
            2 => Some(Self::Html),
            3 => Some(Self::File),
            4 => Some(Self::Image),
            5 => Some(Self::Rtf),
            6 => Some(Self::Color),
            _ => None,
        }
    }

    pub fn as_u8(self) -> u8 {
        self as u8
    }

    pub fn is_media_or_file(self) -> bool {
        matches!(self, Self::File | Self::Image)
    }
}

/// Metadata for a single file or directory inside a File/Folder paste item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// POSIX-style relative path inside the copied set (validated against path traversal).
    pub relative_path: String,
    pub size_bytes: u64,
    /// BLAKE3-256 cryptographic digest of file contents (all zeros for directories).
    pub blake3: [u8; 32],
    pub is_dir: bool,
    pub unix_mode: Option<u32>,
}

/// Reference to a lazily-fetched binary blob (image or file bundle).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobRef {
    /// BLAKE3-256 hash of the blob (for single images/files) or canonical manifest hash for directories.
    pub blob_hash: [u8; 32],
    pub total_size_bytes: u64,
    /// Original filename if single file/image.
    pub file_name: Option<String>,
    /// Image dimensions when `rep_type == PasteType::Image`.
    pub image_width: Option<u32>,
    pub image_height: Option<u32>,
    /// Optional small preview thumbnail (WebP/PNG bytes, typically ≤ 32 KiB) carried inline for instant UI display.
    pub thumbnail_bytes: Option<Vec<u8>>,
    /// Per-file entries when `rep_type == PasteType::File`.
    pub file_manifest: Vec<FileEntry>,
}

/// Single representation inside an atomic multi-representation clipboard record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasteRepresentation {
    pub rep_type: PasteType,
    pub mime_type: String,
    /// Inline UTF-8 / HTML / RTF / Color payload bytes (absent when stored as lazy blob).
    pub inline_data: Option<Vec<u8>>,
    /// Lazy blob descriptor for images and files.
    pub blob_ref: Option<BlobRef>,
    /// Total byte size of this representation.
    pub size_bytes: u64,
}

/// Hybrid Logical Clock timestamp providing strict total ordering across devices without trusting wall clocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct HlcTimestamp {
    pub physical_ms: u64,
    pub logical: u32,
    pub node_id: DeviceId,
}

impl HlcTimestamp {
    pub fn zero(node_id: DeviceId) -> Self {
        Self {
            physical_ms: 0,
            logical: 0,
            node_id,
        }
    }

    pub fn new(physical_ms: u64, logical: u32, node_id: DeviceId) -> Self {
        Self {
            physical_ms,
            logical,
            node_id,
        }
    }
}

/// Normalized color payload when `PasteType::Color` is detected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColorInfo {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
    pub hex: String,
}

/// Source channel from which an ephemeral one-time verification code was captured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OtpChannel {
    Sms,
    Email,
    Notification,
    Clipboard,
    Imap,
    Shortcut,
}

impl OtpChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sms => "sms",
            Self::Email => "email",
            Self::Notification => "notification",
            Self::Clipboard => "clipboard",
            Self::Imap => "imap",
            Self::Shortcut => "shortcut",
        }
    }

    pub fn from_str_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "sms" | "text" | "messages" => Some(Self::Sms),
            "email" | "mail" => Some(Self::Email),
            "notification" | "notif" => Some(Self::Notification),
            "clipboard" | "clip" => Some(Self::Clipboard),
            "imap" => Some(Self::Imap),
            "shortcut" | "shortcuts" => Some(Self::Shortcut),
            _ => None,
        }
    }
}

/// Structured ephemeral OTP metadata synced alongside a minimal code-only `PasteRecord`.
///
/// Privacy invariant: `OtpInfo` never stores or transmits full SMS/email message bodies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OtpInfo {
    /// Formatted code as captured or clean display form (e.g. `"482910"` or `"G-482910"`).
    pub code: String,
    /// Stripped of spaces/hyphens for cross-source deduplication & pasting (e.g. `"482910"`).
    pub normalized_code: String,
    /// Human-readable service name when inferred (e.g. `"GitHub"`, `"Chase"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_name: Option<String>,
    /// Registrable domain hint when inferred (e.g. `"github.com"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_hint: Option<String>,
    pub channel: OtpChannel,
    /// Short safe sender label (e.g. `"GitHub"` or `"no-reply@github.com"`), never full body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_label: Option<String>,
    /// Extraction confidence score (`0..=100`).
    pub confidence: u8,
    /// Unix timestamp in milliseconds when the code was pasted/consumed on any Circle device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumed_at_ms: Option<u64>,
    /// Deadline for a code badge attached to a clipboard record that must be retained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge_expires_at_ms: Option<u64>,
}

/// Intent-driven Smart View lens classification layered over UniSync's lossless 7-type model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SmartLens {
    Codes,
    Notes,
    WebContacts,
    DevDesign,
    Media,
    Files,
}

impl SmartLens {
    pub const ALL: [SmartLens; 6] = [
        Self::Codes,
        Self::Notes,
        Self::WebContacts,
        Self::DevDesign,
        Self::Media,
        Self::Files,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Codes => "codes",
            Self::Notes => "notes",
            Self::WebContacts => "web_contacts",
            Self::DevDesign => "dev_design",
            Self::Media => "media",
            Self::Files => "files",
        }
    }

    pub fn display_label(self) -> &'static str {
        match self {
            Self::Codes => "Codes (OTP)",
            Self::Notes => "Notes & Docs",
            Self::WebContacts => "Web & Contacts",
            Self::DevDesign => "Dev & Design",
            Self::Media => "Media",
            Self::Files => "Files",
        }
    }

    pub fn from_str_loose(raw: &str) -> Option<Self> {
        let normalized: String = raw
            .trim()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        match normalized.as_str() {
            "codes" | "code" | "otp" | "otps" | "codesotp" => Some(Self::Codes),
            "notes" | "note" | "docs" | "notesdocs" | "text" => Some(Self::Notes),
            "webcontacts" | "web" | "contacts" | "links" => Some(Self::WebContacts),
            "devdesign" | "dev" | "design" | "developer" => Some(Self::DevDesign),
            "media" | "images" | "image" => Some(Self::Media),
            "files" | "file" => Some(Self::Files),
            _ => None,
        }
    }
}

/// Kind of actionable entity detected locally in a clipboard record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectedEntityKind {
    Otp,
    Email,
    Phone,
    TrackingNumber,
    Jwt,
    Uuid,
    Json,
    Color,
    Url,
}

/// Locally detected actionable entity for UniSync Smart Cards (zero network calls).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedEntity {
    pub kind: DetectedEntityKind,
    pub value: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<String>,
}

/// Atomic multi-representation clipboard item synced across the Signed Device Circle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasteRecord {
    pub id: Uuid,
    pub origin_device_id: DeviceId,
    pub created_hlc: HlcTimestamp,
    pub updated_hlc: HlcTimestamp,
    /// Most recent clipboard capture when it differs from the initial copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copied_hlc: Option<Box<HlcTimestamp>>,
    pub primary_type: PasteType,
    /// BLAKE3-256 content hash over the canonical primary representation for deduplication & integrity.
    pub content_hash: [u8; 32],
    pub representations: Vec<PasteRepresentation>,
    pub source_app_id: Option<String>,
    pub source_app_name: Option<String>,
    pub is_code_snippet: bool,
    pub code_language: Option<String>,
    pub color_info: Option<ColorInfo>,
    pub is_pinned: bool,
    pub is_deleted: bool,
    pub tags: Vec<String>,
    pub ocr_text: Option<String>,
    pub url_title: Option<String>,
    pub total_size_bytes: u64,
    pub expires_at_ms: Option<u64>,
    /// Multi-hop cross-subnet relay loop guard.
    pub relay_seen: Vec<DeviceId>,
    /// Optional structured metadata when this record represents an ephemeral verification code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub otp_info: Option<OtpInfo>,
}

impl PasteRecord {
    pub fn last_copied_hlc(&self) -> HlcTimestamp {
        self.copied_hlc.as_deref().copied().unwrap_or(self.created_hlc)
    }

    /// Returns the best plain-text preview string for search indexing or UI cards.
    pub fn plain_text_preview(&self) -> Option<String> {
        // Prefer explicit Text or Url inline representation
        for preferred in [PasteType::Text, PasteType::Url, PasteType::Color] {
            if let Some(rep) = self.representations.iter().find(|r| r.rep_type == preferred) {
                if let Some(bytes) = &rep.inline_data {
                    if let Ok(s) = std::str::from_utf8(bytes) {
                        return Some(s.to_string());
                    }
                }
            }
        }
        // Fallback to any inline UTF-8 representation
        for rep in &self.representations {
            if let Some(bytes) = &rep.inline_data {
                if let Ok(s) = std::str::from_utf8(bytes) {
                    return Some(s.to_string());
                }
            }
        }
        // Fallback to OCR text or filenames
        if let Some(ocr) = &self.ocr_text {
            return Some(ocr.clone());
        }
        for rep in &self.representations {
            if let Some(blob) = &rep.blob_ref {
                if !blob.file_manifest.is_empty() {
                    let names: Vec<&str> = blob
                        .file_manifest
                        .iter()
                        .take(5)
                        .map(|e| e.relative_path.as_str())
                        .collect();
                    return Some(names.join(", "));
                }
                if let Some(name) = &blob.file_name {
                    return Some(name.clone());
                }
            }
        }
        None
    }

    /// Validates all file paths in any `FileEntry` manifest to prevent path traversal attacks.
    pub fn validate_file_paths(&self) -> Result<(), String> {
        for rep in &self.representations {
            if let Some(blob) = &rep.blob_ref {
                for entry in &blob.file_manifest {
                    validate_clipboard_relative_path(&entry.relative_path)?;
                }
                if let Some(name) = &blob.file_name {
                    if name.contains('/') {
                        return Err(format!("invalid file_name: {name}"));
                    }
                    validate_clipboard_relative_path(name)
                        .map_err(|e| format!("invalid file_name ({name}): {e}"))?;
                }
            }
        }
        Ok(())
    }
}

/// Strict path traversal guard for incoming remote file manifests.
pub fn validate_relative_path(path: &str) -> Result<(), String> {
    validate_clipboard_relative_path(path)?;
    #[cfg(windows)]
    for segment in path.split('/') {
        if !valid_windows_file_name(segment) {
            return Err(format!("This file name cannot be saved on Windows: {segment}"));
        }
    }
    Ok(())
}

/// Clipboard metadata uses portable relative paths. The destination filesystem
/// determines how each component is named when the attachment is materialized.
pub fn validate_clipboard_relative_path(path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Err("empty relative path".into());
    }
    if path.starts_with('/') || path.starts_with('\\') {
        return Err(format!("absolute path rejected: {path}"));
    }
    if path.contains('\\') || path.contains('\0') {
        return Err(format!("invalid separator or NUL in path: {path}"));
    }
    // Reject Windows drive prefixes like C:foo
    if path.len() >= 2 && path.as_bytes()[1] == b':' {
        return Err(format!("drive prefix rejected: {path}"));
    }
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(format!("unsafe path segment in: {path}"));
        }
    }
    Ok(())
}

#[cfg(any(windows, test))]
pub fn valid_windows_file_name(name: &str) -> bool {
    if name.ends_with([' ', '.'])
        || name
            .chars()
            .any(|c| c.is_ascii_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
    {
        return false;
    }
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let device_number = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT"));
    !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        && !matches!(device_number, Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
}

#[cfg(test)]
#[test]
fn windows_clipboard_file_names_are_compatible_with_native_file_actions() {
    assert!(valid_windows_file_name("README (1).md"));
    assert!(valid_windows_file_name("résumé.md"));
    assert!(!valid_windows_file_name("document:revision"));
    assert!(!valid_windows_file_name("AUX.txt"));
    assert!(!valid_windows_file_name("file. "));
}

#[cfg(test)]
#[test]
fn blob_file_name_rejects_unsafe_paths_but_accepts_portable_metadata() {
    let make_record = |name: &str| PasteRecord {
        id: Uuid::now_v7(),
        origin_device_id: DeviceId([1; 16]),
        created_hlc: HlcTimestamp::zero(DeviceId([1; 16])),
        updated_hlc: HlcTimestamp::zero(DeviceId([1; 16])),
        copied_hlc: None,
        primary_type: PasteType::File,
        content_hash: [0; 32],
        representations: vec![PasteRepresentation {
            rep_type: PasteType::File,
            mime_type: "application/octet-stream".into(),
            inline_data: None,
            blob_ref: Some(BlobRef {
                blob_hash: [0; 32],
                total_size_bytes: 0,
                file_name: Some(name.into()),
                image_width: None,
                image_height: None,
                thumbnail_bytes: None,
                file_manifest: vec![],
            }),
            size_bytes: 0,
        }],
        source_app_id: None,
        source_app_name: None,
        is_code_snippet: false,
        code_language: None,
        color_info: None,
        is_pinned: false,
        is_deleted: false,
        tags: vec![],
        ocr_text: None,
        url_title: None,
        total_size_bytes: 0,
        expires_at_ms: None,
        relay_seen: vec![],
        otp_info: None,
    };

    assert!(make_record("report.pdf").validate_file_paths().is_ok());
    for bad in ["", ".", "..", "a/b", "a\\b", "C:evil.txt", "bad\0name.txt"] {
        assert!(
            make_record(bad).validate_file_paths().is_err(),
            "expected rejection for {bad:?}"
        );
    }
    for name in ["CON", "NUL.txt", "AUX", "COM1.log", "file:ads", "trail."] {
        assert!(make_record(name).validate_file_paths().is_ok());
    }
}

/// Space bitmask constant allowing Personal Space only (`0b01`).
pub const SPACE_MASK_PERSONAL: u8 = 0b01;

/// Space bitmask constant allowing Work Space only (`0b10`).
pub const SPACE_MASK_WORK: u8 = 0b10;

/// Space bitmask constant allowing both Personal and Work Spaces (`0b11`).
pub const SPACE_MASK_DUAL: u8 = 0b11;

/// Logical Personal vs. Work partition inside a Personal Signed Device Circle (v5.1 Spaces).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum SpaceId {
    #[default]
    Personal = 0,
    Work = 1,
}

impl SpaceId {
    pub fn as_u8(self) -> u8 {
        self as u8
    }

    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Personal),
            1 => Some(Self::Work),
            _ => None,
        }
    }

    pub fn bit_mask(self) -> u8 {
        match self {
            Self::Personal => SPACE_MASK_PERSONAL,
            Self::Work => SPACE_MASK_WORK,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Personal => "personal",
            Self::Work => "work",
        }
    }

    pub fn display_label(self) -> &'static str {
        match self {
            Self::Personal => "Personal",
            Self::Work => "Work",
        }
    }

    pub fn from_str_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "personal" | "home" | "private" | "0" => Some(Self::Personal),
            "work" | "office" | "corp" | "business" | "1" => Some(Self::Work),
            _ => None,
        }
    }
}

/// Hardware Space role describing which Spaces a device in a Personal Circle is authorized to sync.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpaceRole {
    PersonalOnly,
    WorkOnly,
    #[default]
    Dual,
}

impl SpaceRole {
    pub fn from_mask(mask: u8) -> Self {
        match mask & SPACE_MASK_DUAL {
            SPACE_MASK_PERSONAL => Self::PersonalOnly,
            SPACE_MASK_WORK => Self::WorkOnly,
            SPACE_MASK_DUAL => Self::Dual,
            _ => Self::PersonalOnly,
        }
    }

    pub fn to_mask(self) -> u8 {
        match self {
            Self::PersonalOnly => SPACE_MASK_PERSONAL,
            Self::WorkOnly => SPACE_MASK_WORK,
            Self::Dual => SPACE_MASK_DUAL,
        }
    }

    pub fn allows(self, space: SpaceId) -> bool {
        (self.to_mask() & space.bit_mask()) != 0
    }
}

/// Controlled single-item cross-Space bridge grant (e.g., `Bridge Once` with optional 15m auto-burn).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgedItemEnvelope {
    pub record: PasteRecord,
    pub source_space: SpaceId,
    pub target_space: SpaceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    pub bridged_at_ms: u64,
}

/// Wrapper pairing an unmodified `PasteRecord` with its v5.1 Space classification and bridge flag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpacedPasteRecord {
    pub record: PasteRecord,
    #[serde(default)]
    pub space_id: SpaceId,
    #[serde(default)]
    pub is_bridged: bool,
}

/// CRDT state mutation synced across all devices in the Signed Device Circle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PasteMutation {
    Delete {
        item_id: Uuid,
        hlc: HlcTimestamp,
    },
    Restore {
        item_id: Uuid,
        hlc: HlcTimestamp,
    },
    SetPinned {
        item_id: Uuid,
        pinned: bool,
        hlc: HlcTimestamp,
    },
    SetTags {
        item_id: Uuid,
        tags: Vec<String>,
        hlc: HlcTimestamp,
    },
    EditText {
        item_id: Uuid,
        new_text: String,
        new_html: Option<String>,
        hlc: HlcTimestamp,
    },
    SetOcrText {
        item_id: Uuid,
        ocr_text: String,
        hlc: HlcTimestamp,
    },
    SetUrlTitle {
        item_id: Uuid,
        url_title: String,
        hlc: HlcTimestamp,
    },
    ConsumeOtp {
        item_id: Uuid,
        consumed_at_ms: u64,
        hlc: HlcTimestamp,
    },
    DismissOtp {
        item_id: Uuid,
        hlc: HlcTimestamp,
    },
    SetSpace {
        item_id: Uuid,
        space_id: SpaceId,
        hlc: HlcTimestamp,
    },
}

impl PasteMutation {
    pub fn item_id(&self) -> Uuid {
        match self {
            Self::Delete { item_id, .. }
            | Self::Restore { item_id, .. }
            | Self::SetPinned { item_id, .. }
            | Self::SetTags { item_id, .. }
            | Self::EditText { item_id, .. }
            | Self::SetOcrText { item_id, .. }
            | Self::SetUrlTitle { item_id, .. }
            | Self::ConsumeOtp { item_id, .. }
            | Self::DismissOtp { item_id, .. }
            | Self::SetSpace { item_id, .. } => *item_id,
        }
    }

    pub fn hlc(&self) -> HlcTimestamp {
        match self {
            Self::Delete { hlc, .. }
            | Self::Restore { hlc, .. }
            | Self::SetPinned { hlc, .. }
            | Self::SetTags { hlc, .. }
            | Self::EditText { hlc, .. }
            | Self::SetOcrText { hlc, .. }
            | Self::SetUrlTitle { hlc, .. }
            | Self::ConsumeOtp { hlc, .. }
            | Self::DismissOtp { hlc, .. }
            | Self::SetSpace { hlc, .. } => *hlc,
        }
    }
}

/// Entry inside a direct any-size file/folder transfer offer (SendAnywhere / LocalSend style).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferFileEntry {
    pub file_index: u32,
    /// POSIX-style relative path (strictly validated against traversal attacks).
    pub relative_path: String,
    pub size_bytes: u64,
    pub is_dir: bool,
    pub mime_type: Option<String>,
    pub unix_mode: Option<u32>,
}

/// Optional per-file byte offset allowing interrupted multi-GB transfers to resume cleanly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferResumeOffset {
    pub file_index: u32,
    pub byte_offset: u64,
}

#[cfg(test)]
mod otp_protocol_tests {
    use super::*;

    /// Exact legacy `PasteRecord` shape (before `otp_info` existed) to verify
    /// backwards-compatible CBOR deserialization against existing peers and SQLite rows.
    #[derive(Serialize)]
    struct LegacyPasteRecord {
        id: Uuid,
        origin_device_id: DeviceId,
        created_hlc: HlcTimestamp,
        updated_hlc: HlcTimestamp,
        primary_type: PasteType,
        content_hash: [u8; 32],
        representations: Vec<PasteRepresentation>,
        source_app_id: Option<String>,
        source_app_name: Option<String>,
        is_code_snippet: bool,
        code_language: Option<String>,
        color_info: Option<ColorInfo>,
        is_pinned: bool,
        is_deleted: bool,
        tags: Vec<String>,
        ocr_text: Option<String>,
        url_title: Option<String>,
        total_size_bytes: u64,
        expires_at_ms: Option<u64>,
        relay_seen: Vec<DeviceId>,
    }

    #[test]
    fn legacy_cbor_paste_record_deserializes_with_none_otp_info() {
        let dev = DeviceId([0xAB; 16]);
        let hlc = HlcTimestamp::new(1_735_000_000_000, 1, dev);
        let legacy = LegacyPasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: dev,
            created_hlc: hlc,
            updated_hlc: hlc,
            primary_type: PasteType::Text,
            content_hash: *blake3::hash(b"hello legacy").as_bytes(),
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Text,
                mime_type: "text/plain".into(),
                inline_data: Some(b"hello legacy".to_vec()),
                blob_ref: None,
                size_bytes: 12,
            }],
            source_app_id: Some("com.example.Notes".into()),
            source_app_name: Some("Notes".into()),
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: true,
            is_deleted: false,
            tags: vec!["legacy".into()],
            ocr_text: None,
            url_title: None,
            total_size_bytes: 12,
            expires_at_ms: None,
            relay_seen: vec![dev],
        };

        let mut cbor = Vec::new();
        ciborium::into_writer(&legacy, &mut cbor).expect("encode legacy CBOR");
        let decoded: PasteRecord =
            ciborium::from_reader(cbor.as_slice()).expect("decode legacy CBOR");
        assert_eq!(decoded.id, legacy.id);
        assert_eq!(decoded.plain_text_preview().as_deref(), Some("hello legacy"));
        assert!(decoded.otp_info.is_none());
        assert!(decoded.is_pinned);
    }

    #[test]
    fn paste_record_with_otp_info_and_mutations_round_trip() {
        let dev = DeviceId([0x42; 16]);
        let hlc = HlcTimestamp::new(1_735_000_000_000, 3, dev);
        let id = Uuid::now_v7();
        let rec = PasteRecord {
            id,
            origin_device_id: dev,
            created_hlc: hlc,
            updated_hlc: hlc,
            copied_hlc: None,
            primary_type: PasteType::Text,
            content_hash: *blake3::hash(b"482910").as_bytes(),
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Text,
                mime_type: "text/plain; charset=utf-8".into(),
                inline_data: Some(b"482910".to_vec()),
                blob_ref: None,
                size_bytes: 6,
            }],
            source_app_id: None,
            source_app_name: Some("Messages".into()),
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: vec![],
            ocr_text: None,
            url_title: None,
            total_size_bytes: 6,
            expires_at_ms: Some(1_735_000_300_000),
            relay_seen: vec![dev],
            otp_info: Some(OtpInfo {
                code: "G-482910".into(),
                normalized_code: "482910".into(),
                service_name: Some("Google".into()),
                domain_hint: Some("google.com".into()),
                channel: OtpChannel::Sms,
                sender_label: Some("Google".into()),
                confidence: 96,
                consumed_at_ms: None,
                badge_expires_at_ms: None,
            }),
        };

        let mut cbor = Vec::new();
        ciborium::into_writer(&rec, &mut cbor).expect("encode CBOR");
        let decoded: PasteRecord = ciborium::from_reader(cbor.as_slice()).expect("decode CBOR");
        assert_eq!(decoded, rec);

        // Verify serde rename_all = snake_case on OtpChannel, SmartLens, DetectedEntityKind
        assert_eq!(serde_json::to_string(&OtpChannel::Imap).unwrap(), "\"imap\"");
        assert_eq!(serde_json::to_string(&SmartLens::WebContacts).unwrap(), "\"web_contacts\"");
        assert_eq!(
            serde_json::to_string(&DetectedEntityKind::TrackingNumber).unwrap(),
            "\"tracking_number\""
        );

        let consume = PasteMutation::ConsumeOtp {
            item_id: id,
            consumed_at_ms: 1_735_000_050_000,
            hlc,
        };
        let dismiss = PasteMutation::DismissOtp { item_id: id, hlc };
        assert_eq!(consume.item_id(), id);
        assert_eq!(consume.hlc(), hlc);
        assert_eq!(dismiss.item_id(), id);
        assert_eq!(dismiss.hlc(), hlc);

        let mut m_buf = Vec::new();
        ciborium::into_writer(&consume, &mut m_buf).expect("encode consume");
        let m_dec: PasteMutation = ciborium::from_reader(m_buf.as_slice()).expect("decode consume");
        assert_eq!(m_dec, consume);

        // Verify PasteType wire discriminants 0..=6 remain unchanged
        for expected in 0u8..=6 {
            let pt = PasteType::from_u8(expected).expect("valid PasteType");
            assert_eq!(pt.as_u8(), expected);
        }
        assert!(PasteType::from_u8(7).is_none());
    }

    #[test]
    fn space_types_envelopes_and_set_space_mutation_round_trip() {
        assert_eq!(SpaceId::default(), SpaceId::Personal);
        assert_eq!(SpaceId::Personal.as_u8(), 0);
        assert_eq!(SpaceId::Work.as_u8(), 1);
        assert_eq!(SpaceId::from_u8(0), Some(SpaceId::Personal));
        assert_eq!(SpaceId::from_u8(1), Some(SpaceId::Work));
        assert_eq!(SpaceId::from_u8(2), None);
        assert_eq!(SpaceId::Personal.bit_mask(), SPACE_MASK_PERSONAL);
        assert_eq!(SpaceId::Work.bit_mask(), SPACE_MASK_WORK);
        assert_eq!(SpaceId::Personal.as_str(), "personal");
        assert_eq!(SpaceId::Work.as_str(), "work");
        assert_eq!(SpaceId::Personal.display_label(), "Personal");
        assert_eq!(SpaceId::Work.display_label(), "Work");
        assert_eq!(SpaceId::from_str_loose(" Personal "), Some(SpaceId::Personal));
        assert_eq!(SpaceId::from_str_loose("WORK"), Some(SpaceId::Work));
        assert_eq!(SpaceId::from_str_loose("unknown"), None);
        assert_eq!(serde_json::to_string(&SpaceId::Work).unwrap(), "\"work\"");

        assert_eq!(SpaceRole::default(), SpaceRole::Dual);
        assert_eq!(SpaceRole::from_mask(SPACE_MASK_PERSONAL), SpaceRole::PersonalOnly);
        assert_eq!(SpaceRole::from_mask(SPACE_MASK_WORK), SpaceRole::WorkOnly);
        assert_eq!(SpaceRole::from_mask(SPACE_MASK_DUAL), SpaceRole::Dual);
        assert_eq!(SpaceRole::PersonalOnly.to_mask(), SPACE_MASK_PERSONAL);
        assert_eq!(SpaceRole::WorkOnly.to_mask(), SPACE_MASK_WORK);
        assert_eq!(SpaceRole::Dual.to_mask(), SPACE_MASK_DUAL);
        assert!(SpaceRole::PersonalOnly.allows(SpaceId::Personal));
        assert!(!SpaceRole::PersonalOnly.allows(SpaceId::Work));
        assert!(!SpaceRole::WorkOnly.allows(SpaceId::Personal));
        assert!(SpaceRole::WorkOnly.allows(SpaceId::Work));
        assert!(SpaceRole::Dual.allows(SpaceId::Personal));
        assert!(SpaceRole::Dual.allows(SpaceId::Work));
        assert_eq!(
            serde_json::to_string(&SpaceRole::PersonalOnly).unwrap(),
            "\"personal_only\""
        );

        let dev = DeviceId([0x77; 16]);
        let hlc = HlcTimestamp::new(1_735_000_000_000, 9, dev);
        let id = Uuid::now_v7();
        let rec = PasteRecord {
            id,
            origin_device_id: dev,
            created_hlc: hlc,
            updated_hlc: hlc,
            copied_hlc: None,
            primary_type: PasteType::Text,
            content_hash: *blake3::hash(b"work-note").as_bytes(),
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Text,
                mime_type: "text/plain".into(),
                inline_data: Some(b"work-note".to_vec()),
                blob_ref: None,
                size_bytes: 9,
            }],
            source_app_id: Some("com.microsoft.VSCode".into()),
            source_app_name: Some("VS Code".into()),
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: vec![],
            ocr_text: None,
            url_title: None,
            total_size_bytes: 9,
            expires_at_ms: None,
            relay_seen: vec![dev],
            otp_info: None,
        };

        let spaced = SpacedPasteRecord {
            record: rec.clone(),
            space_id: SpaceId::Work,
            is_bridged: true,
        };
        let mut s_buf = Vec::new();
        ciborium::into_writer(&spaced, &mut s_buf).unwrap();
        let s_dec: SpacedPasteRecord = ciborium::from_reader(s_buf.as_slice()).unwrap();
        assert_eq!(s_dec, spaced);

        let bridged = BridgedItemEnvelope {
            record: rec,
            source_space: SpaceId::Personal,
            target_space: SpaceId::Work,
            expires_at_ms: Some(1_735_000_900_000),
            bridged_at_ms: 1_735_000_000_000,
        };
        let mut b_buf = Vec::new();
        ciborium::into_writer(&bridged, &mut b_buf).unwrap();
        let b_dec: BridgedItemEnvelope = ciborium::from_reader(b_buf.as_slice()).unwrap();
        assert_eq!(b_dec, bridged);

        let set_space = PasteMutation::SetSpace {
            item_id: id,
            space_id: SpaceId::Work,
            hlc,
        };
        assert_eq!(set_space.item_id(), id);
        assert_eq!(set_space.hlc(), hlc);
        let mut m_buf = Vec::new();
        ciborium::into_writer(&set_space, &mut m_buf).unwrap();
        let m_dec: PasteMutation = ciborium::from_reader(m_buf.as_slice()).unwrap();
        assert_eq!(m_dec, set_space);
    }
}
