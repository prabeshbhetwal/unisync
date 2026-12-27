//! 6-Layer Local Sensitive Item Shield for LAN Team Circle Batch Dispatch.
//!
//! Executes 100% locally with zero network requests in `< 2 ms` per item (capped at 64 KiB
//! of inspected text per representation/OCR buffer) to automatically detect and quarantine:
//!
//! 1. **Layer 1 (`OtpCode`):** Ephemeral 2FA / OTP records, expiring clips, or clean OTP tokens.
//! 2. **Layer 2 (`JwtOrBearer`):** Locally verified JWTs, `Authorization: Bearer/Basic` headers,
//!    and session cookies (`sessionid=`, `connect.sid=`, `__Secure-`).
//! 3. **Layer 3 (`SecretCredential`):** PEM private keys, cloud/API tokens (AWS, GitHub, Stripe,
//!    OpenAI/Anthropic, Slack, Google, npm, Linear, SendGrid), DB URIs with inline passwords,
//!    and `.env` secret assignments.
//! 4. **Layer 4 (`PasswordHeuristic`):** Single-line high-entropy tokens (`H >= 3.80 bits/char`,
//!    `>= 3` character classes, excluding benign URLs, UUIDs, colors, hex digests, file paths,
//!    CSS custom properties, and ISO timestamps) OR items captured from known password managers.
//! 5. **Layer 5 (`SensitiveFileOrOcr`):** Sensitive filenames (`.env*`, `*.pem`, `*.key`, `*.p12`,
//!    `*.pfx`, `id_rsa`, `id_ed25519`, `*.kdbx`, `*.unisync-backup`, `credentials.json`,
//!    `*secret*`, `*private*key*`), Layers 1–3 firing on screenshot `ocr_text`, plus the `CD-15`
//!    Pending OCR advisory when an image has not finished local OCR indexing.
//! 6. **Layer 6 (`PersonalSpaceGuard`, `CD-19`):** Auto-excludes `SpaceId::Personal` items when
//!    dispatching to a `SpaceId::Work` Team Circle unless explicitly overridden by the sender.

use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;
use regex::{Regex, RegexSet};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;
use unisync_protocol::{
    BlobRef, DeviceId, HlcTimestamp, OtpChannel, PasteRecord, PasteRepresentation, PasteType, SpaceId,
    TeamItemPayload, TeamOfferItemSummary,
};
use uuid::Uuid;

/// Maximum UTF-8 byte prefix inspected per text/OCR buffer (64 KiB, matching `smart.rs`).
pub const MAX_SHIELD_INSPECT_BYTES: usize = 64 * 1024;

/// Narrowed default delivery TTL (15 minutes) recommended when a sender explicitly overrides
/// a quarantined sensitive item.
pub const DEFAULT_OVERRIDDEN_SECRET_TTL_MS: u64 = 15 * 60 * 1000;

/// Minimum Shannon entropy threshold (bits/char) for Layer 4 password heuristic.
const PASSWORD_ENTROPY_THRESHOLD_BITS: f64 = 3.80;

/// Classification rule triggered by the 6-Layer Local Sensitive Item Shield.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShieldRule {
    OtpCode,
    JwtOrBearer,
    SecretCredential,
    PasswordHeuristic,
    SensitiveFileOrOcr,
    PersonalSpaceGuard,
}

/// Severity of a [`ShieldMatch`]. `Critical` and `High` auto-exclude items by default;
/// `Advisory` warns the sender without excluding the item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShieldSeverity {
    Critical,
    High,
    Advisory,
}

/// Local OCR indexing state for an image item (used by `CD-15` Pending OCR advisory).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrStatus {
    #[default]
    NotApplicable,
    Pending,
    Completed,
    Failed,
}

/// Individual sensitive-content finding attached to a [`ShieldVerdict`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShieldMatch {
    pub rule: ShieldRule,
    pub severity: ShieldSeverity,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub masked_preview: Option<String>,
}

/// Contextual metadata supplied alongside a [`PasteRecord`] during screening.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShieldContext {
    pub item_space: SpaceId,
    pub target_team_space: SpaceId,
    pub ocr_status: OcrStatus,
}

impl Default for ShieldContext {
    fn default() -> Self {
        Self {
            item_space: SpaceId::Personal,
            target_team_space: SpaceId::Work,
            ocr_status: OcrStatus::NotApplicable,
        }
    }
}

impl ShieldContext {
    /// Context for a `Work` Space item targeting a `Work` Team Circle (Layer 6 clean).
    pub fn work_item() -> Self {
        Self {
            item_space: SpaceId::Work,
            target_team_space: SpaceId::Work,
            ocr_status: OcrStatus::NotApplicable,
        }
    }

    /// Context for a `Personal` Space item targeting a `Work` Team Circle (triggers Layer 6).
    pub fn personal_item() -> Self {
        Self::default()
    }

    /// Context with explicit item and target team spaces.
    pub fn with_spaces(item_space: SpaceId, target_team_space: SpaceId) -> Self {
        Self {
            item_space,
            target_team_space,
            ocr_status: OcrStatus::NotApplicable,
        }
    }

    /// Attaches an [`OcrStatus`] to this context.
    pub fn with_ocr_status(mut self, ocr_status: OcrStatus) -> Self {
        self.ocr_status = ocr_status;
        self
    }
}

/// Local screening verdict for a single clipboard item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShieldVerdict {
    pub item_id: Uuid,
    pub excluded_by_default: bool,
    pub matches: Vec<ShieldMatch>,
    pub pending_ocr_advisory: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_ttl_ms: Option<u64>,
}

/// Aggregate screening report across a staged Team Circle dispatch batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchShieldReport {
    pub verdicts: Vec<ShieldVerdict>,
    pub clean_count: usize,
    pub excluded_count: usize,
    pub pending_ocr_count: usize,
}

/// Masks a raw secret, OTP, or token so UI previews never expose raw sensitive characters.
///
/// Examples:
/// - `"482910"` -> `"482 •••"`
/// - `"sk_live_51Nabcdef9xQ"` -> `"sk_live_•••••9xQ"`
pub fn mask_secret_preview(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "••••".to_string();
    }
    if trimmed.starts_with("-----BEGIN ") && trimmed.contains("PRIVATE KEY") {
        return "-----BEGIN ••• PRIVATE KEY-----".to_string();
    }

    let chars: Vec<char> = trimmed.chars().collect();
    let len = chars.len();

    if len <= 4 {
        return "••••".to_string();
    }

    if crate::otp::is_clean_single_token_otp(trimmed)
        || (len == 6 && chars.iter().all(|c| c.is_ascii_digit()))
    {
        let head: String = chars.iter().take(3).collect();
        return format!("{head} •••");
    }

    if len <= 10 {
        let head: String = chars.iter().take(2).collect();
        return format!("{head}••••••");
    }

    if len <= 15 {
        let head: String = chars.iter().take(3).collect();
        let tail: String = chars[len - 2..].iter().collect();
        return format!("{head}•••••{tail}");
    }

    // For longer provider-prefixed credentials (e.g. `sk_live_...`, `ghp_...`, `sk-proj-...`),
    // preserve only the non-secret provider prefix (up to 8 chars) and final 3 characters.
    let prefix_len = detect_known_prefix_len(trimmed).unwrap_or(4).min(len - 4);
    let head: String = chars.iter().take(prefix_len).collect();
    let tail: String = chars[len - 3..].iter().collect();
    format!("{head}•••••{tail}")
}

fn detect_known_prefix_len(s: &str) -> Option<usize> {
    const PREFIXES: &[&str] = &[
        "github_pat_",
        "sk_live_",
        "rk_live_",
        "sk-proj-",
        "sk-ant-",
        "lin_api_",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "npm_",
        "xoxb-",
        "xoxa-",
        "xoxp-",
        "xoxr-",
        "xoxs-",
        "AIza",
        "AKIA",
        "ASIA",
        "SG.",
    ];
    for prefix in PREFIXES {
        if s.starts_with(prefix) {
            return Some(prefix.chars().count().min(11));
        }
    }
    None
}

/// Computes Shannon entropy in bits per Unicode scalar value.
pub fn shannon_entropy_bits(s: &str) -> f64 {
    let total = s.chars().count();
    if total == 0 {
        return 0.0;
    }
    let mut counts: HashMap<char, usize> = HashMap::new();
    for ch in s.chars() {
        *counts.entry(ch).or_insert(0) += 1;
    }
    let total_f = total as f64;
    counts.values().fold(0.0, |acc, &count| {
        let p = count as f64 / total_f;
        acc - p * p.log2()
    })
}

/// Screens a single [`PasteRecord`] locally across all 6 shield layers.
pub fn screen_item(record: &PasteRecord, ctx: &ShieldContext) -> ShieldVerdict {
    let mut matches: Vec<ShieldMatch> = Vec::new();
    let inline_text = extract_inline_text(record);

    // ── Layer 1: Ephemeral 2FA / OTP ────────────────────────────────────────────
    let mut layer1_hit = false;
    if let Some(ref otp) = record.otp_info {
        let label = match otp.service_name.as_deref() {
            Some(svc) if !svc.trim().is_empty() => format!("2FA Code ({svc})"),
            _ => "2FA Code".to_string(),
        };
        matches.push(ShieldMatch {
            rule: ShieldRule::OtpCode,
            severity: ShieldSeverity::Critical,
            label,
            masked_preview: Some(mask_secret_preview(&otp.code)),
        });
        layer1_hit = true;
    } else if record.expires_at_ms.is_some() {
        matches.push(ShieldMatch {
            rule: ShieldRule::OtpCode,
            severity: ShieldSeverity::Critical,
            label: "Ephemeral / Expiring Clip".to_string(),
            masked_preview: inline_text.map(mask_secret_preview),
        });
        layer1_hit = true;
    }

    if let Some(text) = inline_text {
        if !layer1_hit {
            if let Some(otp_match) = detect_text_otp(text) {
                matches.push(otp_match);
                layer1_hit = true;
            }
        }

        // ── Layer 2: JWTs, Authorization Headers & Session Cookies ──────────────
        let l2_before = matches.len();
        scan_jwt_or_bearer(text, &mut matches);
        let layer2_hit = matches.len() > l2_before;

        // ── Layer 3: API Keys, Cloud Secrets, PEM Keys, DB URIs, .env Lines ─────
        let l3_before = matches.len();
        scan_secret_credentials(text, &mut matches);
        let layer3_hit = matches.len() > l3_before;

        // ── Layer 4 (Part A): High-Entropy Password-Like Single-Line Token ──────
        if !layer1_hit && !layer2_hit && !layer3_hit {
            if let Some(pw_match) = detect_password_heuristic(record, text) {
                matches.push(pw_match);
            }
        }
    }

    // Formatted copies travel along with the plain text and can carry more
    // than it shows, for example in a link target.
    for rep in &record.representations {
        if !matches!(rep.rep_type, PasteType::Html | PasteType::Rtf) {
            continue;
        }
        let Some(markup) = rep.inline_data.as_deref() else { continue };
        let markup = String::from_utf8_lossy(&markup[..markup.len().min(MAX_SHIELD_INSPECT_BYTES)]);
        let mut found = Vec::new();
        scan_jwt_or_bearer(&markup, &mut found);
        scan_secret_credentials(&markup, &mut found);
        found.retain(|m| !matches.iter().any(|known| known.label == m.label));
        matches.extend(found);
    }

    // ── Layer 4 (Part B): Password-Manager Source App Check ─────────────────────
    if let Some(pm_label) = detect_password_manager_source(record) {
        matches.push(ShieldMatch {
            rule: ShieldRule::PasswordHeuristic,
            severity: ShieldSeverity::High,
            label: format!("Password Manager ({pm_label})"),
            masked_preview: inline_text.map(mask_secret_preview),
        });
    }

    // ── Layer 5: Sensitive File Basenames, Screenshot OCR Secrets & Pending OCR ─
    scan_sensitive_files(record, &mut matches);

    let mut pending_ocr_advisory = false;
    if record.primary_type == PasteType::Image {
        if let Some(ocr) = record.ocr_text.as_deref() {
            let capped_ocr = truncate_utf8_prefix(ocr, MAX_SHIELD_INSPECT_BYTES);
            scan_ocr_secrets(capped_ocr, &mut matches);
        } else if ctx.ocr_status == OcrStatus::Pending {
            pending_ocr_advisory = true;
            matches.push(ShieldMatch {
                rule: ShieldRule::SensitiveFileOrOcr,
                severity: ShieldSeverity::Advisory,
                label: "OCR still scanning — verify image before sending".to_string(),
                masked_preview: None,
            });
        }
    }

    // ── Layer 6: Personal Space Guard (CD-19) ───────────────────────────────────
    if ctx.target_team_space == SpaceId::Work && ctx.item_space == SpaceId::Personal {
        matches.push(ShieldMatch {
            rule: ShieldRule::PersonalSpaceGuard,
            severity: ShieldSeverity::High,
            label: "Personal Space item (auto-excluded from Work Team)".to_string(),
            masked_preview: None,
        });
    }

    let excluded_by_default = matches
        .iter()
        .any(|m| matches!(m.severity, ShieldSeverity::Critical | ShieldSeverity::High));
    let recommended_ttl_ms = excluded_by_default.then_some(DEFAULT_OVERRIDDEN_SECRET_TTL_MS);

    ShieldVerdict {
        item_id: record.id,
        excluded_by_default,
        matches,
        pending_ocr_advisory,
        recommended_ttl_ms,
    }
}

/// Whether what an offer already shows suggests sensitive content.
pub(crate) fn offer_looks_sensitive(item: &TeamOfferItemSummary) -> bool {
    content_looks_sensitive(item.primary_type, Some(item.title_preview.as_bytes().to_vec()), None, &item.file_names)
}

/// Screens received content on this device.
pub(crate) fn payload_looks_sensitive(payload: &TeamItemPayload) -> bool {
    let mut files = Vec::new();
    for blob in payload.representations.iter().filter_map(|r| r.blob_ref.as_ref()) {
        files.extend(blob.file_name.clone());
        files.extend(blob.file_manifest.iter().map(|f| f.relative_path.clone()));
    }
    let text = payload.representations.iter()
        .filter(|r| !matches!(r.rep_type, PasteType::Html | PasteType::Rtf))
        .find_map(|r| r.inline_data.clone());
    content_looks_sensitive(payload.primary_type, text, payload.ocr_text.clone(), &files)
}

/// How much of one part is looked at again together with the next one.
pub(crate) const SCREEN_OVERLAP_BYTES: usize = 4 * 1024;

/// Screens a whole received text or its formatting, not only the beginning.
pub(crate) fn text_looks_sensitive(bytes: &[u8]) -> bool {
    let step = MAX_SHIELD_INSPECT_BYTES - SCREEN_OVERLAP_BYTES;
    (0..bytes.len()).step_by(step).any(|start| {
        let end = bytes.len().min(start + MAX_SHIELD_INSPECT_BYTES);
        let part = String::from_utf8_lossy(&bytes[start..end]);
        let mut found = Vec::new();
        scan_jwt_or_bearer(&part, &mut found);
        scan_secret_credentials(&part, &mut found);
        found.iter().any(|m| matches!(m.severity, ShieldSeverity::Critical | ShieldSeverity::High))
    })
}

fn content_looks_sensitive(
    primary_type: PasteType,
    text: Option<Vec<u8>>,
    ocr_text: Option<String>,
    files: &[String],
) -> bool {
    let nobody = DeviceId([0; 16]);
    let hlc = HlcTimestamp::new(0, 0, nobody);
    let mut representations = vec![PasteRepresentation {
        rep_type: PasteType::Text,
        mime_type: "text/plain".into(),
        size_bytes: text.as_ref().map_or(0, Vec::len) as u64,
        inline_data: text,
        blob_ref: None,
    }];
    representations.extend(files.iter().map(|name| PasteRepresentation {
        rep_type: PasteType::File,
        mime_type: String::new(),
        inline_data: None,
        blob_ref: Some(BlobRef {
            blob_hash: [0; 32],
            total_size_bytes: 0,
            file_name: Some(name.clone()),
            image_width: None,
            image_height: None,
            thumbnail_bytes: None,
            file_manifest: Vec::new(),
        }),
        size_bytes: 0,
    }));
    let record = PasteRecord {
        id: Uuid::nil(),
        origin_device_id: nobody,
        created_hlc: hlc,
        updated_hlc: hlc,
        primary_type,
        content_hash: [0; 32],
        representations,
        source_app_id: None,
        source_app_name: None,
        is_code_snippet: false,
        code_language: None,
        color_info: None,
        is_pinned: false,
        is_deleted: false,
        tags: Vec::new(),
        ocr_text,
        url_title: None,
        total_size_bytes: 0,
        expires_at_ms: None,
        relay_seen: Vec::new(),
        otp_info: None,
    };
    screen_item(&record, &ShieldContext::work_item()).excluded_by_default
}

/// Screens a batch of staged items locally and summarizes clean, excluded, and pending-OCR counts.
pub fn screen_batch(items: &[(&PasteRecord, ShieldContext)]) -> BatchShieldReport {
    let mut verdicts = Vec::with_capacity(items.len());
    let mut clean_count = 0usize;
    let mut excluded_count = 0usize;
    let mut pending_ocr_count = 0usize;

    for (record, ctx) in items {
        let verdict = screen_item(record, ctx);
        if verdict.excluded_by_default {
            excluded_count += 1;
        }
        if verdict.pending_ocr_advisory {
            pending_ocr_count += 1;
        }
        if !verdict.excluded_by_default && !verdict.pending_ocr_advisory {
            clean_count += 1;
        }
        verdicts.push(verdict);
    }

    BatchShieldReport {
        verdicts,
        clean_count,
        excluded_count,
        pending_ocr_count,
    }
}

fn truncate_utf8_prefix(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn extract_inline_text(record: &PasteRecord) -> Option<&str> {
    if matches!(record.primary_type, PasteType::Image) {
        return None;
    }
    for preferred in [PasteType::Text, PasteType::Url, PasteType::Color] {
        if let Some(rep) = record.representations.iter().find(|r| r.rep_type == preferred) {
            if let Some(bytes) = &rep.inline_data {
                if let Ok(s) = std::str::from_utf8(bytes) {
                    return Some(truncate_utf8_prefix(s, MAX_SHIELD_INSPECT_BYTES));
                }
            }
        }
    }
    for rep in &record.representations {
        if let Some(bytes) = &rep.inline_data {
            if let Ok(s) = std::str::from_utf8(bytes) {
                return Some(truncate_utf8_prefix(s, MAX_SHIELD_INSPECT_BYTES));
            }
        }
    }
    None
}

fn detect_text_otp(text: &str) -> Option<ShieldMatch> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if crate::otp::is_clean_single_token_otp(trimmed) {
        return Some(ShieldMatch {
            rule: ShieldRule::OtpCode,
            severity: ShieldSeverity::Critical,
            label: "2FA Code".to_string(),
            masked_preview: Some(mask_secret_preview(trimmed)),
        });
    }
    // Check bounded verification prose (e.g. copied SMS/email OTP or WebOTP line) via `crate::otp`.
    if trimmed.len() <= 512 {
        static OTP_CFG: OnceLock<crate::otp::OtpConfig> = OnceLock::new();
        let cfg = OTP_CFG.get_or_init(crate::otp::OtpConfig::default);
        let input = crate::otp::OtpCaptureInput {
            raw_text: trimmed.to_string(),
            title: None,
            sender: None,
            app_id: None,
            app_name: None,
            channel: OtpChannel::Clipboard,
            received_at_ms: 1,
        };
        if let Some(extracted) = crate::otp::extract_otp(&input, cfg) {
            if extracted.otp_info.confidence >= 80 {
                let label = match extracted.otp_info.service_name.as_deref() {
                    Some(svc) if !svc.trim().is_empty() => format!("2FA Code ({svc})"),
                    _ => "2FA Code".to_string(),
                };
                return Some(ShieldMatch {
                    rule: ShieldRule::OtpCode,
                    severity: ShieldSeverity::Critical,
                    label,
                    masked_preview: Some(mask_secret_preview(&extracted.code)),
                });
            }
        }
    }
    None
}

fn decode_b64url_json_object(segment: &str) -> bool {
    if segment.is_empty() || segment.len() > 16 * 1024 {
        return false;
    }
    let Ok(bytes) = URL_SAFE_NO_PAD
        .decode(segment)
        .or_else(|_| URL_SAFE.decode(segment))
    else {
        return false;
    };
    matches!(
        serde_json::from_slice::<serde_json::Value>(&bytes),
        Ok(serde_json::Value::Object(_))
    )
}

fn scan_jwt_or_bearer(text: &str, out: &mut Vec<ShieldMatch>) {
    static RE_JWT: OnceLock<Regex> = OnceLock::new();
    static RE_AUTH_HEADER: OnceLock<Regex> = OnceLock::new();
    static RE_SESSION_COOKIE: OnceLock<Regex> = OnceLock::new();

    if text.contains("eyJ") {
        let re_jwt = RE_JWT.get_or_init(|| {
            Regex::new(r"(?-u)\b(eyJ[A-Za-z0-9_-]{4,})\.([A-Za-z0-9_-]{4,})\.([A-Za-z0-9_-]*)\b")
                .expect("valid jwt regex")
        });
        for caps in re_jwt.captures_iter(text).take(2) {
            let Some(full) = caps.get(0) else { continue };
            let Some(hdr) = caps.get(1) else { continue };
            let Some(pay) = caps.get(2) else { continue };
            if decode_b64url_json_object(hdr.as_str()) && decode_b64url_json_object(pay.as_str()) {
                out.push(ShieldMatch {
                    rule: ShieldRule::JwtOrBearer,
                    severity: ShieldSeverity::Critical,
                    label: "JWT Token".to_string(),
                    masked_preview: Some(mask_secret_preview(full.as_str())),
                });
                break;
            }
        }
    }

    if text.as_bytes().contains(&b':') {
        let re_auth = RE_AUTH_HEADER.get_or_init(|| {
            Regex::new(r"(?i-u:authorization)[ \t]*:[ \t]*(?i-u:(bearer|basic))[ \t]+(\S{12,})")
                .expect("valid auth header regex")
        });
        if let Some(caps) = re_auth.captures(text) {
            let scheme = caps.get(1).map(|m| m.as_str()).unwrap_or("Bearer");
            let token = caps.get(2).map(|m| m.as_str()).unwrap_or("");
            let scheme_label = if scheme.eq_ignore_ascii_case("basic") {
                "Authorization Basic Header"
            } else {
                "Authorization Bearer Header"
            };
            out.push(ShieldMatch {
                rule: ShieldRule::JwtOrBearer,
                severity: ShieldSeverity::Critical,
                label: scheme_label.to_string(),
                masked_preview: Some(mask_secret_preview(token)),
            });
        }
    }

    if text.as_bytes().contains(&b'=') {
        let re_cookie = RE_SESSION_COOKIE.get_or_init(|| {
            Regex::new(
                r#"((?i-u:sessionid|connect\.sid|__secure-[A-Za-z0-9_.-]*))[ \t]*=[ \t]*([^\s;,"']{4,})"#,
            )
            .expect("valid session cookie regex")
        });
        for caps in re_cookie.captures_iter(text) {
            let Some(full) = caps.get(0) else { continue };
            if full.start() > 0 {
                let prev = text.as_bytes()[full.start() - 1];
                if !matches!(prev, b' ' | b'\t' | b'\r' | b'\n' | b';' | b',' | b'"' | b'\'') {
                    continue;
                }
            }
            let name = caps.get(1).map(|m| m.as_str()).unwrap_or("session");
            let val = caps.get(2).map(|m| m.as_str()).unwrap_or("");
            out.push(ShieldMatch {
                rule: ShieldRule::JwtOrBearer,
                severity: ShieldSeverity::Critical,
                label: format!("Session Cookie ({name})"),
                masked_preview: Some(mask_secret_preview(val)),
            });
            break;
        }
    }
}

fn scan_secret_credentials(text: &str, out: &mut Vec<ShieldMatch>) {
    struct CredentialSpec {
        prefilter: &'static str,
        pattern: &'static str,
        label: &'static str,
    }

    const SPECS: &[CredentialSpec] = &[
        CredentialSpec {
            prefilter: r"-----BEGIN ",
            pattern: r"(?-u)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----",
            label: "PEM Private Key",
        },
        CredentialSpec {
            prefilter: r"AKIA|ASIA",
            pattern: r"(?-u)\b(?:AKIA|ASIA)[0-9A-Za-z]{16}\b",
            label: "AWS Access Key",
        },
        CredentialSpec {
            prefilter: r"ghp_|gho_|ghu_|ghs_|github_pat_",
            pattern: r"(?-u)\b(?:ghp_|gho_|ghu_|ghs_|github_pat_)[0-9A-Za-z_]{12,}\b",
            label: "GitHub Token",
        },
        CredentialSpec {
            prefilter: r"sk_live_|rk_live_",
            pattern: r"(?-u)\b(?:sk_live_|rk_live_)[0-9A-Za-z]{12,}\b",
            label: "Stripe Live Key",
        },
        CredentialSpec {
            prefilter: r"sk-proj-|sk-ant-",
            pattern: r"(?-u)\b(?:sk-proj-|sk-ant-)[0-9A-Za-z_-]{12,}\b",
            label: "AI API Key",
        },
        CredentialSpec {
            prefilter: r"xoxb-|xoxa-|xoxp-|xoxr-|xoxs-",
            pattern: r"(?-u)\bxox[baprs]-[0-9A-Za-z-]{10,}\b",
            label: "Slack Token",
        },
        CredentialSpec {
            prefilter: r"AIza",
            pattern: r"(?-u)\bAIza[0-9A-Za-z\-_]{35}\b",
            label: "Google API Key",
        },
        CredentialSpec {
            prefilter: r"npm_",
            pattern: r"(?-u)\bnpm_[0-9A-Za-z]{12,}\b",
            label: "npm Token",
        },
        CredentialSpec {
            prefilter: r"lin_api_",
            pattern: r"(?-u)\blin_api_[0-9A-Za-z]{12,}\b",
            label: "Linear API Key",
        },
        CredentialSpec {
            prefilter: r"SG\.",
            pattern: r"(?-u)\bSG\.[0-9A-Za-z_-]{10,}\.[0-9A-Za-z_-]{10,}\b",
            label: "SendGrid API Key",
        },
    ];

    static CRED_QUICK_CHECK: OnceLock<Regex> = OnceLock::new();
    static CRED_PREFILTER: OnceLock<RegexSet> = OnceLock::new();
    static CRED_REGEXES: OnceLock<Vec<Regex>> = OnceLock::new();
    static RE_DB_URI: OnceLock<Regex> = OnceLock::new();
    static RE_ENV_SECRET: OnceLock<Regex> = OnceLock::new();

    let quick = CRED_QUICK_CHECK.get_or_init(|| {
        Regex::new(
            r"-----BEGIN |AKIA|ASIA|ghp_|gho_|ghu_|ghs_|github_pat_|sk_live_|rk_live_|sk-proj-|sk-ant-|xoxb-|xoxa-|xoxp-|xoxr-|xoxs-|AIza|npm_|lin_api_|SG\.",
        )
        .expect("valid credential quick prefilter")
    });
    let mut specific_hit = false;
    if quick.is_match(text) {
        let set = CRED_PREFILTER.get_or_init(|| {
            RegexSet::new(SPECS.iter().map(|s| s.prefilter)).expect("valid credential prefilter set")
        });
        let set_matches = set.matches(text);
        if set_matches.matched_any() {
            let regexes = CRED_REGEXES.get_or_init(|| {
                SPECS
                    .iter()
                    .map(|s| Regex::new(s.pattern).expect("valid credential regex"))
                    .collect()
            });
            for idx in set_matches.iter() {
                if let Some(m) = regexes[idx].find(text) {
                    specific_hit = true;
                    out.push(ShieldMatch {
                        rule: ShieldRule::SecretCredential,
                        severity: ShieldSeverity::Critical,
                        label: SPECS[idx].label.to_string(),
                        masked_preview: Some(mask_secret_preview(m.as_str())),
                    });
                }
            }
        }
    }

    if text.as_bytes().contains(&b'@') && text.contains("://") {
        let re_db = RE_DB_URI.get_or_init(|| {
            Regex::new(
                r"(?i-u:\b(?:postgres|postgresql|mysql|mongodb\+srv|mongodb|redis|rediss)://)[^:\s/]+:[^@\s]+@[^\s]+",
            )
            .expect("valid db uri regex")
        });
        if let Some(m) = re_db.find(text) {
            specific_hit = true;
            out.push(ShieldMatch {
                rule: ShieldRule::SecretCredential,
                severity: ShieldSeverity::Critical,
                label: "Database URI with Password".to_string(),
                masked_preview: Some(mask_secret_preview(m.as_str())),
            });
        }
    }

    if !specific_hit && (text.as_bytes().contains(&b'=') || text.as_bytes().contains(&b':')) {
        let re_env = RE_ENV_SECRET.get_or_init(|| {
            Regex::new(
                r#"((?i-u:(?:api_key|secret|token|password|private_key))[A-Za-z0-9_-]*)["']?[ \t]*[:=][ \t]*['"]?([^\s'"`,;{}]{10,})"#,
            )
            .expect("valid env secret regex")
        });
        for caps in re_env.captures_iter(text) {
            let val = caps.get(2).map(|m| m.as_str()).unwrap_or("");
            if !is_benign_code_type_or_call(val) {
                let key_kind = caps.get(1).map(|m| m.as_str()).unwrap_or("secret");
                out.push(ShieldMatch {
                    rule: ShieldRule::SecretCredential,
                    severity: ShieldSeverity::Critical,
                    label: format!("Secret Assignment ({key_kind})"),
                    masked_preview: Some(mask_secret_preview(val)),
                });
                break;
            }
        }
    }
}

fn is_benign_code_type_or_call(val: &str) -> bool {
    val.ends_with("()")
        || val.starts_with("Option<")
        || val.starts_with("Result<")
        || val.starts_with("Vec<")
        || val.starts_with("HashMap<")
}

fn detect_password_heuristic(record: &PasteRecord, text: &str) -> Option<ShieldMatch> {
    let trimmed = text.trim();
    // Fast byte-length short-circuit avoids scanning 64 KiB strings char-by-char.
    if trimmed.len() < 8 || trimmed.len() > 256 {
        return None;
    }
    let char_count = trimmed.chars().count();
    if !(8..=64).contains(&char_count) || trimmed.chars().any(char::is_whitespace) {
        return None;
    }

    if is_allowlisted_benign_token(record, trimmed) {
        return None;
    }

    let has_upper = trimmed.chars().any(|c| c.is_ascii_uppercase());
    let has_lower = trimmed.chars().any(|c| c.is_ascii_lowercase());
    let has_digit = trimmed.chars().any(|c| c.is_ascii_digit());
    let has_symbol = trimmed.chars().any(|c| !c.is_ascii_alphanumeric());
    let classes = [has_upper, has_lower, has_digit, has_symbol]
        .into_iter()
        .filter(|&b| b)
        .count();

    if classes < 3 {
        return None;
    }

    let entropy = shannon_entropy_bits(trimmed);
    if entropy < PASSWORD_ENTROPY_THRESHOLD_BITS {
        return None;
    }

    Some(ShieldMatch {
        rule: ShieldRule::PasswordHeuristic,
        severity: ShieldSeverity::High,
        label: "High-Entropy Password-Like Token".to_string(),
        masked_preview: Some(mask_secret_preview(trimmed)),
    })
}

fn is_allowlisted_benign_token(record: &PasteRecord, token: &str) -> bool {
    // 1. Valid URLs
    if record.primary_type == PasteType::Url {
        return true;
    }
    let lower = token.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("ftp://")
        || lower.starts_with("mailto:")
        || lower.starts_with("ws://")
        || lower.starts_with("wss://")
        || lower.starts_with("unisync://")
    {
        return true;
    }

    // 2. UUIDs
    if Uuid::parse_str(token).is_ok() {
        return true;
    }

    // 3. HEX / RGB / OKLCH / HSL colors
    if record.color_info.is_some()
        || crate::policy::parse_color(token).is_some()
        || lower.starts_with("oklch(")
        || lower.starts_with("oklab(")
        || lower.starts_with("rgba(")
        || lower.starts_with("hsl(")
        || lower.starts_with("hsla(")
    {
        return true;
    }

    // 4. Hex-only digests (MD5 32, SHA-1 40, SHA-256/BLAKE3 64, SHA-512 128)
    let digest_body = lower
        .strip_prefix("0x")
        .or_else(|| lower.strip_prefix("b3:"))
        .or_else(|| lower.strip_prefix("sha256:"))
        .or_else(|| lower.strip_prefix("sha1:"))
        .or_else(|| lower.strip_prefix("md5:"))
        .unwrap_or(&lower);
    if matches!(digest_body.len(), 32 | 40 | 64 | 128)
        && digest_body.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return true;
    }

    // 5. CSS custom properties (`--surface-elev-2`)
    if let Some(rest) = token.strip_prefix("--") {
        if !rest.is_empty()
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return true;
        }
    }

    // 6. File paths (POSIX, relative, UNC, Windows drive letter, or path with known code/doc ext)
    if is_benign_file_path(token) {
        return true;
    }

    // 7. ISO-8601 timestamps (e.g. `2026-12-17T08:56:35.123Z`)
    if is_iso8601_timestamp(token) {
        return true;
    }

    false
}

fn is_benign_file_path(token: &str) -> bool {
    let bytes = token.as_bytes();
    let has_win_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');
    let starts_path = token.starts_with('/')
        || token.starts_with("~/")
        || token.starts_with("./")
        || token.starts_with("../")
        || token.starts_with("\\\\")
        || has_win_drive;

    let sep_count = token.matches('/').count() + token.matches('\\').count();
    if !starts_path && sep_count == 0 {
        return false;
    }

    let check_body = if has_win_drive { &token[2..] } else { token };
    let path_chars_only = check_body.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(b, b'/' | b'\\' | b'.' | b'-' | b'_' | b'~' | b'@')
    });
    if !path_chars_only {
        return false;
    }

    if starts_path || sep_count >= 2 {
        return true;
    }

    // Single separator like `src/app.tsx`: require a recognizable file extension.
    if let Some((_, ext)) = token.rsplit_once('.') {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "rs" | "ts"
                | "tsx"
                | "js"
                | "jsx"
                | "py"
                | "md"
                | "json"
                | "toml"
                | "yaml"
                | "yml"
                | "png"
                | "jpg"
                | "jpeg"
                | "webp"
                | "svg"
                | "pdf"
                | "txt"
                | "html"
                | "css"
                | "sql"
                | "sh"
                | "go"
                | "java"
                | "kt"
                | "swift"
                | "c"
                | "cpp"
                | "h"
                | "zip"
                | "tar"
                | "gz"
                | "csv"
                | "xml"
                | "lock"
        )
    } else {
        false
    }
}

fn is_iso8601_timestamp(token: &str) -> bool {
    static RE_ISO8601: OnceLock<Regex> = OnceLock::new();
    let re = RE_ISO8601.get_or_init(|| {
        Regex::new(r"^\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:\.\d{1,9})?(?:Z|[+-]\d{2}:?\d{2})?$")
            .expect("valid iso8601 regex")
    });
    re.is_match(token)
}

fn detect_password_manager_source(record: &PasteRecord) -> Option<&'static str> {
    const PASSWORD_MANAGERS: &[(&str, &str)] = &[
        ("1password", "1Password"),
        ("onepassword", "1Password"),
        ("agilebits", "1Password"),
        ("bitwarden", "Bitwarden"),
        ("keepassxc", "KeePassXC"),
        ("keepass", "KeePass"),
        ("com.apple.passwords", "Apple Passwords"),
        ("apple passwords", "Apple Passwords"),
        ("keychainaccess", "Keychain Access"),
        ("keychain access", "Keychain Access"),
        ("dashlane", "Dashlane"),
        ("protonpass", "Proton Pass"),
        ("proton pass", "Proton Pass"),
        ("me.proton.pass", "Proton Pass"),
        ("lastpass", "LastPass"),
        ("enpass", "Enpass"),
        ("nordpass", "NordPass"),
        ("vaultwarden", "Vaultwarden"),
    ];

    for field in [
        record.source_app_id.as_deref(),
        record.source_app_name.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let lower = field.trim().to_ascii_lowercase();
        if lower.is_empty() {
            continue;
        }
        // Match standalone Apple "Passwords" app name carefully without hitting generic words.
        if lower == "passwords" || lower == "passwords.app" {
            return Some("Apple Passwords");
        }
        for &(needle, label) in PASSWORD_MANAGERS {
            if lower.contains(needle) {
                return Some(label);
            }
        }
    }
    None
}

fn scan_sensitive_files(record: &PasteRecord, out: &mut Vec<ShieldMatch>) {
    let mut seen_names: Vec<String> = Vec::new();
    for rep in &record.representations {
        let Some(ref blob) = rep.blob_ref else {
            continue;
        };
        if let Some(ref fname) = blob.file_name {
            check_basename(fname, &mut seen_names, out);
        }
        for entry in &blob.file_manifest {
            if !entry.is_dir {
                check_basename(&entry.relative_path, &mut seen_names, out);
            }
        }
    }
}

fn check_basename(path: &str, seen: &mut Vec<String>, out: &mut Vec<ShieldMatch>) {
    let basename = path.rsplit(['/', '\\']).next().unwrap_or(path).trim();
    if basename.is_empty() || !is_sensitive_filename(basename) {
        return;
    }
    let key = basename.to_ascii_lowercase();
    if seen.contains(&key) {
        return;
    }
    seen.push(key);
    out.push(ShieldMatch {
        rule: ShieldRule::SensitiveFileOrOcr,
        severity: ShieldSeverity::High,
        label: format!("Sensitive File ({basename})"),
        masked_preview: Some(basename.to_string()),
    });
}

fn is_sensitive_filename(basename: &str) -> bool {
    let lower = basename.to_ascii_lowercase();
    lower == ".env"
        || lower.starts_with(".env.")
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".p12")
        || lower.ends_with(".pfx")
        || lower.ends_with(".kdbx")
        || lower.ends_with(".unisync-backup")
        || lower == "id_rsa"
        || lower == "id_ed25519"
        || lower == "id_ecdsa"
        || lower == "id_dsa"
        || lower == "credentials.json"
        || lower.contains("secret")
        || lower
            .find("private")
            .is_some_and(|idx| lower[idx + "private".len()..].contains("key"))
}

fn scan_ocr_secrets(ocr_text: &str, out: &mut Vec<ShieldMatch>) {
    let mut inner: Vec<ShieldMatch> = Vec::new();
    if let Some(otp) = detect_text_otp(ocr_text) {
        inner.push(otp);
    }
    scan_jwt_or_bearer(ocr_text, &mut inner);
    scan_secret_credentials(ocr_text, &mut inner);

    for m in inner {
        out.push(ShieldMatch {
            rule: ShieldRule::SensitiveFileOrOcr,
            severity: ShieldSeverity::High,
            label: format!("Screenshot OCR: {}", m.label),
            masked_preview: m.masked_preview,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use unisync_protocol::{
        BlobRef, ColorInfo, DeviceId, FileEntry, HlcTimestamp, OtpInfo, PasteRepresentation,
    };

    fn make_text_record(text: &str) -> PasteRecord {
        let dev = DeviceId([1; 16]);
        let hlc = HlcTimestamp::new(1_735_000_000_000, 0, dev);
        let bytes = text.as_bytes().to_vec();
        PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: dev,
            created_hlc: hlc,
            updated_hlc: hlc,
            primary_type: PasteType::Text,
            content_hash: *blake3::hash(&bytes).as_bytes(),
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Text,
                mime_type: "text/plain; charset=utf-8".into(),
                inline_data: Some(bytes.clone()),
                blob_ref: None,
                size_bytes: bytes.len() as u64,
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
            total_size_bytes: bytes.len() as u64,
            expires_at_ms: None,
            relay_seen: vec![dev],
            otp_info: None,
        }
    }

    fn make_image_record(ocr_text: Option<&str>, file_name: Option<&str>) -> PasteRecord {
        let mut rec = make_text_record("");
        rec.primary_type = PasteType::Image;
        rec.representations = vec![PasteRepresentation {
            rep_type: PasteType::Image,
            mime_type: "image/png".into(),
            inline_data: None,
            blob_ref: Some(BlobRef {
                blob_hash: [0x22; 32],
                total_size_bytes: 1024,
                file_name: file_name.map(str::to_string),
                image_width: Some(1280),
                image_height: Some(720),
                thumbnail_bytes: None,
                file_manifest: vec![],
            }),
            size_bytes: 1024,
        }];
        rec.ocr_text = ocr_text.map(str::to_string);
        rec
    }

    fn make_file_record(paths: &[&str], file_name: Option<&str>) -> PasteRecord {
        let mut rec = make_text_record("");
        rec.primary_type = PasteType::File;
        let manifest = paths
            .iter()
            .map(|p| FileEntry {
                relative_path: (*p).to_string(),
                size_bytes: 256,
                blake3: [0x33; 32],
                is_dir: false,
                unix_mode: None,
            })
            .collect();
        rec.representations = vec![PasteRepresentation {
            rep_type: PasteType::File,
            mime_type: "application/octet-stream".into(),
            inline_data: None,
            blob_ref: Some(BlobRef {
                blob_hash: [0x44; 32],
                total_size_bytes: 256,
                file_name: file_name.map(str::to_string),
                image_width: None,
                image_height: None,
                thumbnail_bytes: None,
                file_manifest: manifest,
            }),
            size_bytes: 256,
        }];
        rec
    }

    #[test]
    fn layer1_catches_otp_records_expiring_clips_and_clean_tokens() {
        let work = ShieldContext::work_item();

        // Explicit otp_info
        let mut otp_rec = make_text_record("482910");
        otp_rec.otp_info = Some(OtpInfo {
            code: "482910".into(),
            normalized_code: "482910".into(),
            service_name: Some("GitHub".into()),
            domain_hint: Some("github.com".into()),
            channel: OtpChannel::Sms,
            sender_label: Some("GitHub".into()),
            confidence: 95,
            consumed_at_ms: None,
        });
        let v1 = screen_item(&otp_rec, &work);
        assert!(v1.excluded_by_default);
        assert_eq!(v1.recommended_ttl_ms, Some(DEFAULT_OVERRIDDEN_SECRET_TTL_MS));
        assert_eq!(v1.matches[0].rule, ShieldRule::OtpCode);
        assert_eq!(v1.matches[0].masked_preview.as_deref(), Some("482 •••"));

        // Expiring clip without otp_info
        let mut exp_rec = make_text_record("temporary token text");
        exp_rec.expires_at_ms = Some(1_900_000_000_000);
        let v2 = screen_item(&exp_rec, &work);
        assert!(v2.excluded_by_default);
        assert_eq!(v2.matches[0].rule, ShieldRule::OtpCode);

        // Clean bare 6-digit OTP token
        let bare_otp = make_text_record("482 910");
        let v3 = screen_item(&bare_otp, &work);
        assert!(v3.excluded_by_default);
        assert_eq!(v3.matches[0].rule, ShieldRule::OtpCode);
        assert_eq!(v3.matches[0].masked_preview.as_deref(), Some("482 •••"));
    }

    #[test]
    fn layer2_catches_jwt_bearer_basic_and_session_cookies() {
        let work = ShieldContext::work_item();

        let hdr = URL_SAFE_NO_PAD.encode(r#"{"alg":"HS256","typ":"JWT"}"#);
        let pay = URL_SAFE_NO_PAD.encode(r#"{"sub":"u42","exp":1900000000}"#);
        let jwt = format!("{hdr}.{pay}.sig_placeholder_value");
        let v_jwt = screen_item(&make_text_record(&jwt), &work);
        assert!(v_jwt.excluded_by_default);
        assert!(v_jwt.matches.iter().any(|m| m.rule == ShieldRule::JwtOrBearer));

        let v_bearer = screen_item(
            &make_text_record("Authorization: Bearer super_secret_bearer_token_12345"),
            &work,
        );
        assert!(v_bearer.excluded_by_default);
        assert!(v_bearer
            .matches
            .iter()
            .any(|m| m.rule == ShieldRule::JwtOrBearer));

        let v_cookie = screen_item(
            &make_text_record("Cookie: __Secure-session=abcdef1234567890; theme=dark"),
            &work,
        );
        assert!(v_cookie.excluded_by_default);
        assert!(v_cookie
            .matches
            .iter()
            .any(|m| m.rule == ShieldRule::JwtOrBearer));
    }

    #[test]
    fn layer3_catches_all_credential_patterns_and_masks_previews() {
        let work = ShieldContext::work_item();
        let samples = [
            concat!(
                "-----BEGIN OPENSSH ",
                "PRIVATE KEY-----\nabc\n-----END OPENSSH ",
                "PRIVATE KEY-----"
            ),
            concat!("AKIA", "IOSFODNN7EXAMPLE"),
            concat!("ghp_", "1234567890abcdef1234567890abcdef1234"),
            concat!("sk_", "live_", "51Nabcdef1234569xQ"),
            concat!("sk-", "proj-", "abc123def456ghi789jkl"),
            concat!("sk-", "ant-", "api03-abcdef1234567890"),
            concat!("xox", "b-1234567890-abcdef123456"),
            concat!("AIza", "SyDaGmWKa4JsXZ-HjGw7ISLn_3namBGqeQe"),
            concat!("npm_", "1234567890abcdef1234567890"),
            concat!("lin_api_", "1234567890abcdef"),
            concat!("SG.", "abcdefghijkl.1234567890abcdef"),
            "postgres://admin:S3cr3tP4ss!@db.internal.local:5432/prod",
            "SERVICE_API_KEY=my_super_secret_key_value_99",
            concat!("STRIPE_SECRET_KEY=", "whsec_", "custom_998877665544"),
            concat!("AWS_SECRET_ACCESS_KEY=", "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"),
        ];

        for raw in samples {
            let v = screen_item(&make_text_record(raw), &work);
            assert!(v.excluded_by_default, "expected exclusion for {raw}");
            let m = v
                .matches
                .iter()
                .find(|m| m.rule == ShieldRule::SecretCredential)
                .unwrap_or_else(|| panic!("expected SecretCredential match for {raw}"));
            let preview = m.masked_preview.as_deref().unwrap();
            assert_ne!(preview, raw, "preview must mask raw secret for {raw}");
            assert!(preview.contains('•'), "preview must contain bullets for {raw}");
        }
    }

    #[test]
    fn layer4_catches_passwords_and_password_managers_while_allowlisting_benign_tokens() {
        let work = ShieldContext::work_item();

        // High-entropy password token -> flagged
        let v_pw = screen_item(&make_text_record("Tr0ub4dor&3!xK9#Lm"), &work);
        assert!(v_pw.excluded_by_default);
        assert!(v_pw
            .matches
            .iter()
            .any(|m| m.rule == ShieldRule::PasswordHeuristic));

        // Password manager source app -> flagged even for benign text
        let mut from_1p = make_text_record("my-vault-note");
        from_1p.source_app_id = Some("com.agilebits.onepassword7".into());
        let v_1p = screen_item(&from_1p, &work);
        assert!(v_1p.excluded_by_default);
        assert!(v_1p
            .matches
            .iter()
            .any(|m| m.rule == ShieldRule::PasswordHeuristic));

        // Allowlisted benign patterns -> clean!
        let mut color_rec = make_text_record("#2FE39A");
        color_rec.color_info = Some(ColorInfo {
            r: 0x2F,
            g: 0xE3,
            b: 0x9A,
            a: 255,
            hex: "#2FE39A".into(),
        });
        assert!(!screen_item(&color_rec, &work).excluded_by_default);

        let benign_samples = [
            "https://example.com/aB3$xY9/docs?ref=42",
            "550e8400-e29b-41d4-a716-446655440000",
            "oklch(0.81 0.17 162)",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "crates/unisync-core/src/team_shield.rs",
            "--surface-elev-specular-2",
            "2026-12-17T08:56:35.489Z",
            "Quarterly Architecture Review Notes",
        ];
        for sample in benign_samples {
            let v = screen_item(&make_text_record(sample), &work);
            assert!(
                !v.excluded_by_default,
                "unexpected false positive for {sample}: {:?}",
                v.matches
            );
        }
    }

    #[test]
    fn layer5_catches_sensitive_files_ocr_secrets_and_pending_ocr_advisory() {
        let work = ShieldContext::work_item();

        // Sensitive files
        let env_file = make_file_record(&["project/.env.production", "project/README.md"], None);
        let v_env = screen_item(&env_file, &work);
        assert!(v_env.excluded_by_default);
        assert!(v_env
            .matches
            .iter()
            .any(|m| m.rule == ShieldRule::SensitiveFileOrOcr));

        let key_file = make_file_record(&[], Some("id_ed25519"));
        assert!(screen_item(&key_file, &work).excluded_by_default);

        // Clean file
        let clean_file = make_file_record(&["docs/Q4-Arch-Spec.pdf"], Some("Q4-Arch-Spec.pdf"));
        assert!(!screen_item(&clean_file, &work).excluded_by_default);

        // Screenshot with AWS key in OCR
        let ocr_img = make_image_record(Some("AWS_ACCESS_KEY_ID=AKIAIOSFODNN7EXAMPLE"), None);
        let v_ocr = screen_item(&ocr_img, &work);
        assert!(v_ocr.excluded_by_default);
        assert!(v_ocr
            .matches
            .iter()
            .any(|m| m.rule == ShieldRule::SensitiveFileOrOcr && m.label.contains("Screenshot OCR")));

        // Screenshot with Pending OCR (CD-15) -> advisory, NOT excluded, NOT clean
        let pending_img = make_image_record(None, Some("Hero-Mesh-v4.png"));
        let pending_ctx = ShieldContext::work_item().with_ocr_status(OcrStatus::Pending);
        let v_pending = screen_item(&pending_img, &pending_ctx);
        assert!(v_pending.pending_ocr_advisory);
        assert!(!v_pending.excluded_by_default);
        assert_eq!(v_pending.matches[0].severity, ShieldSeverity::Advisory);
    }

    #[test]
    fn layer6_personal_space_guard_and_batch_report_and_latency() {
        let clean_work = make_text_record("Design sprint agenda for Room 4B");
        let personal_note = make_text_record("Personal grocery list");
        let pending_img = make_image_record(None, Some("diagram.png"));

        // Default ShieldContext has item_space = Personal, target_team_space = Work -> Layer 6 triggers!
        let v_personal = screen_item(&personal_note, &ShieldContext::default());
        assert!(v_personal.excluded_by_default);
        assert!(v_personal
            .matches
            .iter()
            .any(|m| m.rule == ShieldRule::PersonalSpaceGuard));

        let report = screen_batch(&[
            (&clean_work, ShieldContext::work_item()),
            (&personal_note, ShieldContext::default()),
            (
                &pending_img,
                ShieldContext::work_item().with_ocr_status(OcrStatus::Pending),
            ),
        ]);
        assert_eq!(report.verdicts.len(), 3);
        assert_eq!(report.clean_count, 1);
        assert_eq!(report.excluded_count, 1);
        assert_eq!(report.pending_ocr_count, 1);

        // Latency sanity check: 64 KiB text must screen well under 2ms after regex warmup.
        let big_text = "Design sprint clean paragraph text without secrets. ".repeat(1400);
        let big_rec = make_text_record(&big_text);
        let _ = screen_item(&big_rec, &ShieldContext::work_item()); // warmup OnceLock
        let start = Instant::now();
        for _ in 0..20 {
            let v = screen_item(&big_rec, &ShieldContext::work_item());
            assert!(!v.excluded_by_default);
        }
        let avg_us = start.elapsed().as_micros() / 20;
        let budget_us = if cfg!(debug_assertions) {
            10_000
        } else {
            2_000
        };
        assert!(
            avg_us < budget_us,
            "shield screening took {avg_us}us/item (budget <{budget_us}us)"
        );
    }
}
