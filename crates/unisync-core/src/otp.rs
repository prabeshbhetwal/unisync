//! Smart, context-aware local OTP extraction & adaptive rule engine.
//!
//! Privacy invariant:
//! - Extraction always runs locally in memory on the receiving device.
//! - [`ExtractedOtp`] and [`OtpInfo`] NEVER contain full SMS/email/notification bodies —
//!   only the extracted verification code, normalized code, safe short service/sender hints,
//!   source channel, confidence score, and TTL expiry timestamp.

use crate::clock::now_unix_ms;
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;
use unisync_protocol::{OtpChannel, OtpInfo};

/// Minimum allowed OTP TTL (60 seconds).
pub const MIN_OTP_TTL_SECS: u64 = 60;
/// Maximum allowed OTP TTL (1 hour).
pub const MAX_OTP_TTL_SECS: u64 = 3600;
/// Default OTP TTL (5 minutes).
pub const DEFAULT_OTP_TTL_SECS: u64 = 300;
/// Default cross-source deduplication window (90 seconds).
pub const DEFAULT_OTP_DEDUP_WINDOW_SECS: u64 = 90;
/// Maximum input text length inspected for OTP extraction (16 KiB).
const MAX_OTP_INSPECT_BYTES: usize = 16 * 1024;
/// Maximum allowed length of a user-defined custom regex pattern.
const MAX_CUSTOM_RULE_PATTERN_LEN: usize = 512;
/// Maximum number of custom OTP rules evaluated.
const MAX_CUSTOM_RULES: usize = 64;
/// Compiled regex size limit (bytes) shared by custom OTP rule validation and extraction.
const CUSTOM_RULE_REGEX_SIZE_LIMIT: usize = 1 << 20;
/// Compiled regex DFA size limit (bytes) shared by custom OTP rule validation and extraction.
const CUSTOM_RULE_REGEX_DFA_SIZE_LIMIT: usize = 1 << 20;

fn default_otp_channel() -> OtpChannel {
    OtpChannel::Clipboard
}

/// Local raw capture input fed to [`extract_otp`]. Never persisted or transmitted.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OtpCaptureInput {
    pub raw_text: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub sender: Option<String>,
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub app_name: Option<String>,
    #[serde(default = "default_otp_channel")]
    pub channel: OtpChannel,
    /// Unix timestamp in milliseconds when the message was received (`0` defaults to now).
    #[serde(default)]
    pub received_at_ms: u64,
}

/// User-defined bounded regex rule for custom / regional / enterprise OTP formats.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomOtpRule {
    pub id: String,
    pub name: String,
    pub pattern: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_hint: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

fn default_ttl_secs() -> u64 {
    DEFAULT_OTP_TTL_SECS
}

fn default_dedup_window_secs() -> u64 {
    DEFAULT_OTP_DEDUP_WINDOW_SECS
}

/// Adaptive per-device OTP engine configuration persisted in `<data_dir>/otp_config.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OtpConfig {
    pub enabled: bool,
    pub auto_copy_incoming: bool,
    pub auto_clear_clipboard_on_expiry: bool,
    pub burn_after_paste: bool,
    pub mask_by_default: bool,
    #[serde(default = "default_ttl_secs")]
    pub default_ttl_secs: u64,
    #[serde(default = "default_dedup_window_secs")]
    pub dedup_window_secs: u64,
    #[serde(default)]
    pub suppressed_senders: Vec<String>,
    #[serde(default)]
    pub suppressed_apps: Vec<String>,
    #[serde(default)]
    pub allowlist_senders: Vec<String>,
    #[serde(default)]
    pub custom_rules: Vec<CustomOtpRule>,
}

impl Default for OtpConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_copy_incoming: true,
            auto_clear_clipboard_on_expiry: true,
            burn_after_paste: false,
            mask_by_default: false,
            default_ttl_secs: DEFAULT_OTP_TTL_SECS,
            dedup_window_secs: DEFAULT_OTP_DEDUP_WINDOW_SECS,
            suppressed_senders: Vec::new(),
            suppressed_apps: Vec::new(),
            allowlist_senders: Vec::new(),
            custom_rules: Vec::new(),
        }
    }
}

impl OtpConfig {
    /// Clamps numeric bounds and normalizes string lists safely.
    pub fn sanitized(mut self) -> Self {
        self.default_ttl_secs = self
            .default_ttl_secs
            .clamp(MIN_OTP_TTL_SECS, MAX_OTP_TTL_SECS);
        self.dedup_window_secs = self.dedup_window_secs.clamp(10, 600);
        self.suppressed_senders = normalize_list(self.suppressed_senders);
        self.suppressed_apps = normalize_list(self.suppressed_apps);
        self.allowlist_senders = normalize_list(self.allowlist_senders);
        self.custom_rules.truncate(MAX_CUSTOM_RULES);
        self
    }

    pub fn add_suppressed_sender(&mut self, sender: &str) {
        let trimmed = sender.trim();
        if trimmed.is_empty() {
            return;
        }
        if !self
            .suppressed_senders
            .iter()
            .any(|s| s.eq_ignore_ascii_case(trimmed))
        {
            self.suppressed_senders.push(trimmed.to_string());
        }
    }

    pub fn add_suppressed_app(&mut self, app: &str) {
        let trimmed = app.trim();
        if trimmed.is_empty() {
            return;
        }
        if !self
            .suppressed_apps
            .iter()
            .any(|s| s.eq_ignore_ascii_case(trimmed))
        {
            self.suppressed_apps.push(trimmed.to_string());
        }
    }
}

fn normalize_list(items: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out.iter().any(|e: &String| e.eq_ignore_ascii_case(trimmed)) {
            out.push(trimmed.to_string());
        }
    }
    out
}

/// Minimal privacy-preserving OTP extraction output (NEVER includes full message body).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractedOtp {
    pub code: String,
    pub normalized_code: String,
    pub otp_info: OtpInfo,
    pub ttl_secs: u64,
    pub expires_at_ms: u64,
}

/// Returns `true` when `raw` is a clean standalone 6-digit (or prefixed like `G-482910`) OTP token
/// with no extra prose — used for auto-tagging plain clipboard captures.
pub fn is_clean_single_token_otp(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 16 || trimmed.contains('\n') || trimmed.contains('\r')
    {
        return false;
    }
    if trimmed.starts_with('#')
        || trimmed.starts_with('$')
        || trimmed.starts_with('+')
        || trimmed.starts_with('€')
        || trimmed.starts_with('£')
    {
        return false;
    }
    static RE_CLEAN_SINGLE: OnceLock<Regex> = OnceLock::new();
    let re = RE_CLEAN_SINGLE.get_or_init(|| {
        Regex::new(r"^(?:[A-Z]{1,2}-\d{6}|\d{6}|\d{3}[-\s]\d{3})$").expect("valid regex")
    });
    re.is_match(trimmed)
}

/// Normalizes a verification code for cross-source deduplication and clean pasting.
///
/// Examples:
/// - `"482 910"` -> `"482910"`
/// - `"482-910"` -> `"482910"`
/// - `"G-482910"` -> `"482910"`
/// - `"WA-482-910"` -> `"482910"`
/// - `"A7K9P2"` -> `"A7K9P2"`
pub fn normalize_otp_code(raw: &str) -> String {
    let trimmed = raw.trim();
    // Strip standard 1-3 uppercase letter service prefix before a numeric OTP (e.g. G-482910, WA-482910)
    let stripped_prefix = if let Some((prefix, rest)) = trimmed.split_once('-') {
        let rest_compact: String = rest
            .chars()
            .filter(|c| !matches!(c, ' ' | '-' | '\u{00A0}'))
            .collect();
        if (1..=3).contains(&prefix.len())
            && prefix.chars().all(|c| c.is_ascii_alphabetic())
            && (4..=8).contains(&rest_compact.len())
            && rest_compact.chars().all(|c| c.is_ascii_digit())
        {
            rest_compact
        } else {
            trimmed
                .chars()
                .filter(|c| !matches!(c, ' ' | '-' | '\u{00A0}'))
                .collect()
        }
    } else {
        trimmed
            .chars()
            .filter(|c| !matches!(c, ' ' | '-' | '\u{00A0}'))
            .collect()
    };
    stripped_prefix
}

/// Runs the local context-aware OTP extraction engine.
///
/// Returns `None` if disabled, suppressed, or if no high-confidence verification code is present.
pub fn extract_otp(input: &OtpCaptureInput, config: &OtpConfig) -> Option<ExtractedOtp> {
    if !config.enabled {
        return None;
    }

    // 1. Check app/sender suppressions before parsing
    if is_suppressed_app(input, config) || is_suppressed_sender(input, config) {
        return None;
    }

    let combined = build_bounded_text(input.title.as_deref(), &input.raw_text);
    if combined.trim().is_empty() {
        return None;
    }

    let now_ms = if input.received_at_ms > 0 {
        input.received_at_ms
    } else {
        now_unix_ms()
    };
    let ttl_secs = parse_expiry_hint_secs(&combined)
        .unwrap_or(config.default_ttl_secs)
        .clamp(MIN_OTP_TTL_SECS, MAX_OTP_TTL_SECS);
    let expires_at_ms = now_ms.saturating_add(ttl_secs.saturating_mul(1000));

    let allowlisted = is_allowlisted_sender(input, config);

    // 2. Evaluate enabled custom user rules first (bounded regex compilation & size limits)
    if let Some((code, service_hint)) = match_custom_rules(&combined, &config.custom_rules) {
        let normalized_code = normalize_otp_code(&code);
        let (inferred_service, domain_hint) =
            infer_service_and_domain(input, &combined, None);
        let service_name = service_hint.or(inferred_service);
        let sender_label = build_safe_sender_label(input, service_name.as_deref(), &normalized_code);
        if sender_label_suppressed(sender_label.as_deref(), config) {
            return None;
        }
        let otp_info = OtpInfo {
            code: code.clone(),
            normalized_code: normalized_code.clone(),
            service_name,
            domain_hint,
            channel: input.channel,
            sender_label,
            confidence: 96,
            consumed_at_ms: None,
        };
        return Some(ExtractedOtp {
            code,
            normalized_code,
            otp_info,
            ttl_secs,
            expires_at_ms,
        });
    }

    // 3. WebOTP standard: `@domain.com #123456`
    if let Some((domain, code)) = match_web_otp(&combined) {
        let normalized_code = normalize_otp_code(&code);
        let (service_name, domain_hint) =
            infer_service_and_domain(input, &combined, Some(&domain));
        let sender_label = build_safe_sender_label(input, service_name.as_deref(), &normalized_code);
        if sender_label_suppressed(sender_label.as_deref(), config) {
            return None;
        }
        let otp_info = OtpInfo {
            code: code.clone(),
            normalized_code: normalized_code.clone(),
            service_name,
            domain_hint,
            channel: input.channel,
            sender_label,
            confidence: 99,
            consumed_at_ms: None,
        };
        return Some(ExtractedOtp {
            code,
            normalized_code,
            otp_info,
            ttl_secs,
            expires_at_ms,
        });
    }

    // 4. Keyword proximity & scored candidate extraction
    let keyword_spans = find_verification_keywords(&combined);
    let has_keyword = !keyword_spans.is_empty();
    let clean_single = is_clean_single_token_otp(input.raw_text.trim())
        && input.title.as_deref().unwrap_or("").trim().is_empty();

    let mut candidates = collect_candidates(&combined, &keyword_spans, allowlisted, clean_single);
    if candidates.is_empty() {
        return None;
    }

    // Sort descending by confidence, breaking ties by preference for 6-digit codes and earlier offset
    candidates.sort_by(|a, b| {
        b.confidence
            .cmp(&a.confidence)
            .then_with(|| (b.normalized.len() == 6).cmp(&(a.normalized.len() == 6)))
            .then_with(|| a.start.cmp(&b.start))
    });

    let best = candidates.into_iter().next()?;
    let min_threshold: u8 = if clean_single {
        70
    } else if has_keyword || allowlisted {
        65
    } else {
        85
    };
    if best.confidence < min_threshold {
        return None;
    }

    let (service_name, domain_hint) = infer_service_and_domain(input, &combined, None);
    let sender_label = build_safe_sender_label(input, service_name.as_deref(), &best.normalized);
    if sender_label_suppressed(sender_label.as_deref(), config) {
        return None;
    }

    let otp_info = OtpInfo {
        code: best.code.clone(),
        normalized_code: best.normalized.clone(),
        service_name,
        domain_hint,
        channel: input.channel,
        sender_label,
        confidence: best.confidence.min(100),
        consumed_at_ms: None,
    };

    Some(ExtractedOtp {
        code: best.code,
        normalized_code: best.normalized,
        otp_info,
        ttl_secs,
        expires_at_ms,
    })
}

pub(crate) fn has_explicit_code_context(text: &str, code: &str) -> bool {
    if code.is_empty() {
        return false;
    }
    if match_web_otp(text).is_some_and(|(_, candidate)| candidate == code) {
        return true;
    }
    static LABEL: OnceLock<Regex> = OnceLock::new();
    let label = LABEL.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)(?:\b(?:one[- ]time (?:code|password|passcode|pin)|",
            r"(?:verification|authentication|security|login|sign[- ]in|2fa) code|otp)\b",
            r"|验证码|驗證碼|認証コード|인증\s*코드|सत्यापन कोड)",
            r"(?:\s+is)?[\s:：=#-]*$"
        )).expect("valid verification label pattern")
    });
    text.match_indices(code).any(|(start, end)| {
        let next = text[start + end.len()..].chars().next();
        !next.is_some_and(|c| c.is_ascii_alphanumeric())
            && label.is_match(slice_before_chars(text, start, 80))
    })
}

fn build_bounded_text(title: Option<&str>, raw_text: &str) -> String {
    let mut combined = String::new();
    if let Some(t) = title.map(str::trim).filter(|s| !s.is_empty()) {
        combined.push_str(t);
        combined.push('\n');
    }
    combined.push_str(raw_text);
    if combined.len() <= MAX_OTP_INSPECT_BYTES {
        return combined;
    }
    let mut end = MAX_OTP_INSPECT_BYTES;
    while end > 0 && !combined.is_char_boundary(end) {
        end -= 1;
    }
    combined.truncate(end);
    combined
}

fn is_suppressed_app(input: &OtpCaptureInput, config: &OtpConfig) -> bool {
    if config.suppressed_apps.is_empty() {
        return false;
    }
    for suppressed in &config.suppressed_apps {
        let pat = suppressed.trim();
        if pat.is_empty() {
            continue;
        }
        let pat_low = pat.to_lowercase();
        if let Some(id) = input.app_id.as_deref() {
            if id.eq_ignore_ascii_case(pat) || id.to_lowercase().contains(&pat_low) {
                return true;
            }
        }
        if let Some(name) = input.app_name.as_deref() {
            if name.eq_ignore_ascii_case(pat) || name.to_lowercase().contains(&pat_low) {
                return true;
            }
        }
    }
    false
}

fn is_suppressed_sender(input: &OtpCaptureInput, config: &OtpConfig) -> bool {
    if config.suppressed_senders.is_empty() {
        return false;
    }
    for suppressed in &config.suppressed_senders {
        let pat = suppressed.trim();
        if pat.is_empty() {
            continue;
        }
        let pat_low = pat.to_lowercase();
        if let Some(sender) = input.sender.as_deref() {
            if sender.eq_ignore_ascii_case(pat) || sender.to_lowercase().contains(&pat_low) {
                return true;
            }
        }
    }
    false
}

fn sender_label_suppressed(label: Option<&str>, config: &OtpConfig) -> bool {
    let Some(label) = label else {
        return false;
    };
    let label_low = label.to_lowercase();
    config.suppressed_senders.iter().any(|s| {
        let pat = s.trim().to_lowercase();
        !pat.is_empty() && (label_low == pat || label_low.contains(&pat))
    })
}

fn is_allowlisted_sender(input: &OtpCaptureInput, config: &OtpConfig) -> bool {
    if config.allowlist_senders.is_empty() {
        return false;
    }
    for entry in &config.allowlist_senders {
        let pat = entry.trim().to_lowercase();
        if pat.is_empty() {
            continue;
        }
        if input
            .sender
            .as_deref()
            .is_some_and(|s| s.to_lowercase().contains(&pat))
            || input
                .title
                .as_deref()
                .is_some_and(|t| t.to_lowercase().contains(&pat))
            || input
                .app_name
                .as_deref()
                .is_some_and(|a| a.to_lowercase().contains(&pat))
        {
            return true;
        }
    }
    false
}

fn compile_custom_otp_regex(pattern: &str) -> Result<Regex, String> {
    let trimmed = pattern.trim();
    if trimmed.is_empty() {
        return Err("OTP regex pattern must not be empty".to_string());
    }
    if pattern.len() > MAX_CUSTOM_RULE_PATTERN_LEN {
        return Err(format!(
            "OTP regex pattern exceeds maximum length of {MAX_CUSTOM_RULE_PATTERN_LEN} bytes"
        ));
    }
    RegexBuilder::new(trimmed)
        .size_limit(CUSTOM_RULE_REGEX_SIZE_LIMIT)
        .dfa_size_limit(CUSTOM_RULE_REGEX_DFA_SIZE_LIMIT)
        .build()
        .map_err(|err| format!("invalid OTP regex pattern: {err}"))
}

/// Validates a custom OTP regex pattern using the exact same `regex::RegexBuilder`
/// configuration and size/DFA limits enforced during runtime extraction.
pub fn validate_otp_regex(pattern: &str) -> Result<(), String> {
    compile_custom_otp_regex(pattern).map(|_| ())
}

fn match_custom_rules(text: &str, rules: &[CustomOtpRule]) -> Option<(String, Option<String>)> {
    for rule in rules.iter().take(MAX_CUSTOM_RULES) {
        if !rule.enabled {
            continue;
        }
        let Ok(re) = compile_custom_otp_regex(&rule.pattern) else {
            continue;
        };
        if let Some(caps) = re.captures(text) {
            let matched = caps
                .get(1)
                .or_else(|| caps.get(0))
                .map(|m| m.as_str().trim().to_string())
                .filter(|s| {
                    let norm = normalize_otp_code(s);
                    (3..=16).contains(&norm.len())
                        && norm.chars().all(|c| c.is_ascii_alphanumeric())
                });
            if let Some(code) = matched {
                let hint = rule
                    .service_hint
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                return Some((code, hint));
            }
        }
    }
    None
}

fn match_web_otp(text: &str) -> Option<(String, String)> {
    static RE_WEB_OTP: OnceLock<Regex> = OnceLock::new();
    let re = RE_WEB_OTP.get_or_init(|| {
        Regex::new(
            r"(?m)@([a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?(?:\.[a-zA-Z0-9-]+)+)\s+#([A-Za-z0-9][A-Za-z0-9-]{2,11})\b",
        )
        .expect("valid webotp regex")
    });
    for caps in re.captures_iter(text) {
        let domain = caps.get(1)?.as_str().to_ascii_lowercase();
        let code = caps.get(2)?.as_str().to_string();
        let norm = normalize_otp_code(&code);
        if (4..=10).contains(&norm.len()) && norm.chars().any(|c| c.is_ascii_digit()) {
            return Some((domain, code));
        }
    }
    None
}

struct Candidate {
    code: String,
    normalized: String,
    start: usize,
    confidence: u8,
}

/// Multi-language verification keywords (EN, ES, FR, DE, PT, JA, ZH, KO, HI/NE).
const VERIFICATION_KEYWORDS: &[(&str, u8)] = &[
    // English (strong)
    ("verification code", 30),
    ("security code", 30),
    ("one-time passcode", 30),
    ("one-time password", 30),
    ("one time passcode", 30),
    ("one time password", 30),
    ("one-time code", 30),
    ("one time code", 30),
    ("authentication code", 30),
    ("login code", 28),
    ("sign-in code", 28),
    ("signin code", 28),
    ("sign in code", 28),
    ("confirmation code", 28),
    ("access code", 26),
    ("passcode", 26),
    ("2fa", 26),
    ("mfa", 24),
    ("otp", 28),
    ("auth code", 28),
    ("temporary code", 26),
    ("secret code", 24),
    ("pin code", 22),
    ("verify your", 20),
    ("verification", 18),
    ("confirm your", 16),
    ("code is", 22),
    ("code:", 22),
    ("use code", 22),
    ("enter code", 22),
    ("your code", 22),
    ("verify", 14),
    // Spanish
    ("código de verificación", 30),
    ("codigo de verificacion", 30),
    ("código de seguridad", 30),
    ("codigo de seguridad", 30),
    ("código de acceso", 28),
    ("codigo de acceso", 28),
    ("código de inicio", 26),
    ("clave temporal", 26),
    ("contraseña de un solo uso", 28),
    ("código", 18),
    ("codigo", 18),
    ("verificación", 18),
    ("verificacion", 18),
    // French
    ("code de vérification", 30),
    ("code de verification", 30),
    ("code de sécurité", 30),
    ("code de securite", 30),
    ("code de confirmation", 28),
    ("code à usage unique", 30),
    ("code a usage unique", 30),
    ("mot de passe à usage unique", 30),
    ("vérification", 18),
    // German
    ("bestätigungscode", 30),
    ("bestaetigungscode", 30),
    ("sicherheitscode", 30),
    ("verifizierungscode", 30),
    ("einmalpasswort", 30),
    ("einmalcode", 30),
    ("anmeldecode", 28),
    ("prüfcode", 28),
    ("pruefcode", 28),
    ("freischaltcode", 28),
    ("bestätigen", 16),
    ("verifizieren", 16),
    // Portuguese
    ("código de verificação", 30),
    ("codigo de verificacao", 30),
    ("código de segurança", 30),
    ("codigo de seguranca", 30),
    ("código de confirmação", 28),
    ("codigo de confirmacao", 28),
    ("senha de uso único", 30),
    ("verificação", 18),
    // Japanese
    ("認証コード", 30),
    ("確認コード", 30),
    ("セキュリティコード", 30),
    ("ワンタイムパスワード", 30),
    ("ログインコード", 28),
    ("パスコード", 26),
    ("認証番号", 28),
    ("確認番号", 26),
    ("暗証番号", 24),
    // Chinese (Simplified & Traditional)
    ("验证码", 30),
    ("驗證碼", 30),
    ("安全码", 30),
    ("安全碼", 30),
    ("校验码", 30),
    ("校驗碼", 30),
    ("动态密码", 30),
    ("動態密碼", 30),
    ("确认码", 28),
    ("確認碼", 28),
    ("登录码", 28),
    ("登錄碼", 28),
    ("一次性密码", 30),
    ("一次性密碼", 30),
    // Korean
    ("인증번호", 30),
    ("인증 코드", 30),
    ("인증코드", 30),
    ("보안코드", 30),
    ("확인코드", 28),
    ("일회용 비밀번호", 30),
    ("로그인 코드", 28),
    // Hindi / Nepali (Devanagari & transliterations)
    ("ओटीपी", 30),
    ("सत्यापन कोड", 30),
    ("सुरक्षा कोड", 30),
    ("प्रमाणीकरण कोड", 30),
    ("कोड", 18),
    ("satyapan", 24),
    ("suraksha code", 26),
    ("pramanikaran", 24),
];

fn find_verification_keywords(text: &str) -> Vec<(usize, usize, u8)> {
    static KEYWORDS: OnceLock<Vec<Regex>> = OnceLock::new();
    let patterns = KEYWORDS.get_or_init(|| {
        VERIFICATION_KEYWORDS.iter().map(|(keyword, _)| {
            regex::RegexBuilder::new(&regex::escape(keyword))
                .case_insensitive(true)
                .build()
                .expect("verification keyword is a literal")
        }).collect()
    });
    let mut hits = Vec::new();
    for (&(kw, weight), pattern) in VERIFICATION_KEYWORDS.iter().zip(patterns) {
        for found in pattern.find_iter(text) {
            let abs = found.start();
            let end = found.end();
            // For short ASCII keywords (like "otp", "2fa", "mfa", "tan"), verify word boundaries
            let ascii_only = kw.is_ascii();
            let boundary_ok = if ascii_only && kw.len() <= 6 {
                let left_ok = abs == 0
                    || !text.as_bytes()[abs - 1].is_ascii_alphanumeric();
                let right_ok = end >= text.len()
                    || !text.as_bytes()[end].is_ascii_alphanumeric();
                left_ok && right_ok
            } else {
                true
            };
            if boundary_ok {
                hits.push((abs, end, weight));
            }
        }
    }
    hits
}

fn nearest_keyword_bonus(start: usize, end: usize, keywords: &[(usize, usize, u8)]) -> (u8, usize) {
    let mut best_bonus = 0u8;
    let mut best_dist = usize::MAX;
    for &(kw_start, kw_end, weight) in keywords {
        let dist = if end <= kw_start {
            kw_start - end
        } else {
            start.saturating_sub(kw_end)
        };
        let proximity_factor: u8 = if dist <= 16 {
            weight
        } else if dist <= 48 {
            weight.saturating_sub(4)
        } else if dist <= 100 {
            weight.saturating_sub(8)
        } else if dist <= 220 {
            weight.saturating_sub(14)
        } else {
            weight / 3
        };
        if proximity_factor > best_bonus || (proximity_factor == best_bonus && dist < best_dist) {
            best_bonus = proximity_factor;
            best_dist = dist;
        }
    }
    (best_bonus, best_dist)
}

fn collect_candidates(
    text: &str,
    keywords: &[(usize, usize, u8)],
    allowlisted: bool,
    clean_single: bool,
) -> Vec<Candidate> {
    static RE_PREFIXED: OnceLock<Regex> = OnceLock::new();
    static RE_GROUPED: OnceLock<Regex> = OnceLock::new();
    static RE_NUMERIC: OnceLock<Regex> = OnceLock::new();
    static RE_ALNUM: OnceLock<Regex> = OnceLock::new();

    let re_prefixed = RE_PREFIXED.get_or_init(|| {
        Regex::new(r"\b([A-Z]{1,3})-(\d{4,8}|\d{3}-\d{3})\b").expect("valid prefixed regex")
    });
    let re_grouped = RE_GROUPED.get_or_init(|| {
        Regex::new(r"\b(\d{3}[-\s]\d{3}|\d{4}[-\s]\d{4}|\d{2}[-\s]\d{2}[-\s]\d{2})\b")
            .expect("valid grouped regex")
    });
    let re_numeric = RE_NUMERIC.get_or_init(|| {
        Regex::new(r"\b(\d{4,8})\b").expect("valid numeric regex")
    });
    let re_alnum = RE_ALNUM.get_or_init(|| {
        Regex::new(r"\b([A-Z0-9]{6,8})\b").expect("valid alnum regex")
    });

    let mut out = Vec::new();
    let mut seen_ranges: Vec<(usize, usize)> = Vec::new();

    // 1. Prefixed codes (e.g. G-482910, WA-482910, FB-123456)
    for caps in re_prefixed.captures_iter(text) {
        let Some(m) = caps.get(0) else { continue };
        let prefix = caps.get(1).map(|p| p.as_str()).unwrap_or("");
        if is_non_otp_prefix(prefix) {
            continue;
        }
        if is_false_positive_context(text, m.start(), m.end(), m.as_str(), keywords) {
            continue;
        }
        let known_otp_prefix = matches!(
            prefix,
            "G" | "WA" | "FB" | "IG" | "MS" | "TW" | "GH" | "DC" | "AM" | "AP"
        );
        let (kw_bonus, _) = nearest_keyword_bonus(m.start(), m.end(), keywords);
        if !known_otp_prefix && kw_bonus == 0 && !allowlisted {
            continue;
        }
        let mut score: u8 = if known_otp_prefix { 88 } else { 66 };
        score = score.saturating_add(kw_bonus / 2);
        if allowlisted {
            score = score.saturating_add(10);
        }
        let code = m.as_str().to_string();
        let normalized = normalize_otp_code(&code);
        seen_ranges.push((m.start(), m.end()));
        out.push(Candidate {
            code,
            normalized,
            start: m.start(),
            confidence: score.min(98),
        });
    }

    // 2. Hyphenated / spaced numeric codes (123-456, 123 456, 1234-5678, 12 34 56)
    for m in re_grouped.find_iter(text) {
        if overlaps_any(&seen_ranges, m.start(), m.end()) {
            continue;
        }
        let raw = m.as_str();
        if is_false_positive_context(text, m.start(), m.end(), raw, keywords) {
            continue;
        }
        let (kw_bonus, kw_dist) = nearest_keyword_bonus(m.start(), m.end(), keywords);
        let normalized = normalize_otp_code(raw);
        let mut score: u8 = if clean_single && normalized.len() == 6 {
            76
        } else if kw_bonus > 0 {
            64u8.saturating_add(kw_bonus)
        } else if allowlisted && normalized.len() == 6 {
            74
        } else {
            40
        };
        if kw_dist <= 24 {
            score = score.saturating_add(6);
        }
        if allowlisted {
            score = score.saturating_add(10);
        }
        seen_ranges.push((m.start(), m.end()));
        out.push(Candidate {
            code: raw.to_string(),
            normalized,
            start: m.start(),
            confidence: score.min(97),
        });
    }

    // 3. Plain 4–8 digit numeric codes
    for m in re_numeric.find_iter(text) {
        if overlaps_any(&seen_ranges, m.start(), m.end()) {
            continue;
        }
        let raw = m.as_str();
        if is_false_positive_context(text, m.start(), m.end(), raw, keywords) {
            continue;
        }
        let (kw_bonus, kw_dist) = nearest_keyword_bonus(m.start(), m.end(), keywords);
        let len = raw.len();
        let mut score: u8 = if clean_single && len == 6 {
            76
        } else if kw_bonus > 0 {
            let base: u8 = match len {
                6 => 66,
                5 | 7 | 8 => 60,
                4 => 54,
                _ => 45,
            };
            base.saturating_add(kw_bonus)
        } else if allowlisted && (4..=8).contains(&len) {
            70
        } else {
            30
        };
        if kw_dist <= 20 && kw_bonus > 0 {
            score = score.saturating_add(6);
        }
        if allowlisted {
            score = score.saturating_add(12);
        }
        // Reject bare years (1990..=2099) unless strongly anchored right next to an OTP keyword
        if len == 4 {
            if let Ok(year) = raw.parse::<u32>() {
                if (1990..=2099).contains(&year) {
                    if kw_bonus < 22 || kw_dist > 25 || is_year_context(text, m.start(), m.end()) {
                        continue;
                    }
                    score = score.saturating_sub(10);
                }
            }
        }
        // Slight penalty for 4-digit codes far from keyword (common for last-4, PINs, amounts)
        if len == 4 && kw_dist > 45 && !allowlisted {
            score = score.saturating_sub(12);
        }
        seen_ranges.push((m.start(), m.end()));
        out.push(Candidate {
            code: raw.to_string(),
            normalized: raw.to_string(),
            start: m.start(),
            confidence: score.min(97),
        });
    }

    // 4. Keyword-anchored 6–8 char mixed alphanumeric codes (e.g. A7K9P2, X4B8M2Q1)
    if !keywords.is_empty() || allowlisted {
        for m in re_alnum.find_iter(text) {
            if overlaps_any(&seen_ranges, m.start(), m.end()) {
                continue;
            }
            let raw = m.as_str();
            let has_letter = raw.bytes().any(|b| b.is_ascii_alphabetic());
            let has_digit = raw.bytes().any(|b| b.is_ascii_digit());
            if !(has_letter && has_digit) {
                continue;
            }
            if is_false_positive_context(text, m.start(), m.end(), raw, keywords) {
                continue;
            }
            let (kw_bonus, kw_dist) = nearest_keyword_bonus(m.start(), m.end(), keywords);
            if kw_bonus < 16 || kw_dist > 80 {
                continue;
            }
            // Reject common unit / date-quarter tokens like "10MINS", "2025Q4", "UTF8", "SHA256"
            if is_non_otp_alnum_token(raw) {
                continue;
            }
            let mut score = 58u8.saturating_add(kw_bonus);
            if kw_dist <= 20 {
                score = score.saturating_add(5);
            }
            if allowlisted {
                score = score.saturating_add(8);
            }
            seen_ranges.push((m.start(), m.end()));
            out.push(Candidate {
                code: raw.to_string(),
                normalized: raw.to_string(),
                start: m.start(),
                confidence: score.min(95),
            });
        }
    }

    out
}

fn overlaps_any(ranges: &[(usize, usize)], start: usize, end: usize) -> bool {
    ranges.iter().any(|&(s, e)| start < e && end > s)
}

fn is_non_otp_prefix(prefix: &str) -> bool {
    matches!(
        prefix,
        "PO" | "INV"
            | "ORD"
            | "NO"
            | "ID"
            | "REF"
            | "US"
            | "UK"
            | "EU"
            | "CA"
            | "AU"
            | "NY"
            | "TX"
            | "FL"
            | "USD"
            | "EUR"
            | "GBP"
            | "AUD"
            | "CAD"
            | "INR"
            | "NPR"
            | "EXT"
            | "TEL"
            | "FAX"
            | "PR"
            | "MR"
            | "CVE"
            | "ISO"
            | "RFC"
            | "UTF"
            | "SHA"
            | "AES"
    )
}

fn is_non_otp_alnum_token(tok: &str) -> bool {
    let low = tok.to_ascii_lowercase();
    low.ends_with("min")
        || low.ends_with("mins")
        || low.ends_with("sec")
        || low.ends_with("secs")
        || low.ends_with("hrs")
        || low.starts_with("sha")
        || low.starts_with("md5")
        || low.starts_with("aes")
        || low.starts_with("utf")
        || low.starts_with("tls")
        || low.starts_with("http")
        || low.starts_with("ipv")
        || low.starts_with("202") && low.contains('q')
}

fn is_year_context(text: &str, start: usize, end: usize) -> bool {
    let before = slice_before_chars(text, start, 28).to_lowercase();
    let after = slice_after_chars(text, end, 20).to_lowercase();
    before.contains('©')
        || before.contains("copyright")
        || before.contains("year")
        || before.contains("since ")
        || before.contains("born ")
        || before.ends_with("in ")
        || before.ends_with("jan ")
        || before.ends_with("feb ")
        || before.ends_with("mar ")
        || before.ends_with("apr ")
        || before.ends_with("may ")
        || before.ends_with("jun ")
        || before.ends_with("jul ")
        || before.ends_with("aug ")
        || before.ends_with("sep ")
        || before.ends_with("oct ")
        || before.ends_with("nov ")
        || before.ends_with("dec ")
        || after.starts_with(" all rights")
}

/// Comprehensive false-positive guard rejecting CSS hex colors, currencies, phone numbers,
/// dates/times, postal/ZIP codes, order/invoice/tracking numbers, URLs, emails, and IPs.
fn is_false_positive_context(
    text: &str,
    start: usize,
    end: usize,
    raw: &str,
    keywords: &[(usize, usize, u8)],
) -> bool {
    let bytes = text.as_bytes();
    let prev_char = text[..start].chars().next_back();
    let next_char = text[end..].chars().next();

    // 1. Inside URL or email address or path (e.g. https://site/482910, user482910@domain, :8080)
    if matches!(prev_char, Some('/' | '@' | '.' | ':')) {
        // Allow "code:123456" (colon right after word) when NOT a time like "14:30" or URL port
        if prev_char == Some(':') {
            let before_colon = text[..start.saturating_sub(1)].chars().next_back();
            let looks_like_time_or_host = before_colon.is_some_and(|c| c.is_ascii_digit())
                || slice_before_chars(text, start, 12).to_lowercase().contains("http")
                || slice_before_chars(text, start, 16).to_lowercase().contains("localhost")
                || slice_before_chars(text, start, 16).to_lowercase().contains(".com")
                || slice_before_chars(text, start, 16).to_lowercase().contains(".org")
                || slice_before_chars(text, start, 16).to_lowercase().contains(".net")
                || slice_before_chars(text, start, 16).to_lowercase().contains(".io");
            if looks_like_time_or_host {
                return true;
            }
        } else {
            return true;
        }
    }
    if matches!(next_char, Some('@' | '/' | '%' | '€' | '£' | '¥' | '₹')) {
        return true;
    }

    // Check if embedded inside a URL token
    if is_inside_url_token(text, start, end) {
        return true;
    }

    // 2. CSS hex color (`#482910`, `#123456`, `#AABBCC`)
    if prev_char == Some('#') {
        let before_hash = slice_before_chars(text, start.saturating_sub(1), 24).to_lowercase();
        let explicitly_code_label = before_hash.trim_end().ends_with("code")
            || before_hash.trim_end().ends_with("otp")
            || before_hash.trim_end().ends_with("pin");
        let looks_like_color = before_hash.contains("color")
            || before_hash.contains("background")
            || before_hash.contains("fill")
            || before_hash.contains("stroke")
            || before_hash.contains("border")
            || before_hash.contains("hex")
            || before_hash.contains("css")
            || before_hash.contains("rgb")
            || (raw.len() == 6 && !explicitly_code_label);
        if looks_like_color || !explicitly_code_label {
            return true;
        }
    }

    // 3. Currencies & financial amounts (`$1,234`, `$1234`, `USD 1234`, `1234.56`, `1,234`)
    if matches!(prev_char, Some('$' | '€' | '£' | '¥' | '₹' | ',')) {
        return true;
    }
    if next_char == Some(',') {
        // e.g. "1,234" or "12,345" — comma immediately followed by digits is a formatted number
        if bytes
            .get(end + 1)
            .is_some_and(|b| b.is_ascii_digit())
        {
            return true;
        }
    }
    if next_char == Some('.') {
        // Decimal number like "1234.56" or IP "192.168" (allow sentence period followed by space/EOF)
        if bytes
            .get(end + 1)
            .is_some_and(|b| b.is_ascii_digit())
        {
            return true;
        }
    }

    let before_ctx = slice_before_chars(text, start, 36).to_lowercase();
    let after_ctx = slice_after_chars(text, end, 28).to_lowercase();
    let before_trim = before_ctx.trim_end();
    let after_trim = after_ctx.trim_start();

    // Currency codes immediately before or after
    const CURRENCIES: &[&str] = &[
        "usd", "eur", "gbp", "aud", "cad", "inr", "npr", "jpy", "chf", "cny", "krw", "rs", "rs.",
        "dollars", "euros", "pounds", "rupees",
    ];
    for cur in CURRENCIES {
        if ends_with_word(before_trim, cur) || starts_with_word(after_trim, cur) {
            return true;
        }
    }

    // 4. Phone numbers (`+1 555-123-4567`, `(555) 123-4567`, `555-1234`, `call 800-555-1234`)
    if prev_char == Some('+') {
        return true;
    }
    if is_part_of_phone_number(text, start, end, raw) {
        return true;
    }

    // 5. Dates & times (`2025-12-12`, `12/31/2025`, `12:30`, `10:45 am`)
    if (prev_char == Some('-') || prev_char == Some('/'))
        && text[..start.saturating_sub(1)]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_digit())
    {
        return true;
    }
    if (next_char == Some('-') || next_char == Some('/'))
        && text[end + 1..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit())
    {
        return true;
    }
    if next_char == Some(':')
        && text[end + 1..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit())
    {
        return true;
    }
    if starts_with_word(after_trim, "am") || starts_with_word(after_trim, "pm") {
        return true;
    }

    // 6. Postal / ZIP codes (`CA 94105`, `NY 10001`, `ZIP 94105`, `94105-1234`)
    if is_postal_code_context(before_trim, after_trim, raw) {
        return true;
    }

    // 7. Order / Invoice / Tracking / Receipt / Ticket / Card-last-4 / Account numbers
    const NEGATIVE_LABELS: &[&str] = &[
        "order",
        "order #",
        "order#",
        "order id",
        "order no",
        "order number",
        "invoice",
        "invoice #",
        "invoice#",
        "inv #",
        "inv#",
        "receipt",
        "receipt #",
        "tracking",
        "tracking #",
        "tracking number",
        "shipment",
        "package",
        "parcel",
        "ticket",
        "ticket #",
        "case #",
        "case id",
        "ref #",
        "ref:",
        "reference #",
        "reference number",
        "booking",
        "reservation",
        "flight",
        "ending in",
        "card ending",
        "account ending",
        "last 4",
        "last four",
        "acct",
        "account #",
        "account number",
        "routing",
        "po box",
        "p.o. box",
        "suite",
        "apt",
        "unit",
        "ext",
        "ext.",
        "extension",
        "fax",
        "tel",
        "phone",
        "call",
        "dial",
        "total",
        "subtotal",
        "amount",
        "balance",
        "paid",
        "charged",
        "price",
        "cost",
        "fee",
        "port",
        "build",
        "version",
        "issue #",
        "pr #",
    ];
    for neg in NEGATIVE_LABELS {
        // Look at the immediate phrase right before the candidate (within 24 chars),
        // skipping an optional `#`, `:`, `is`, `no.` connector.
        let near_before = slice_before_chars(text, start, 28).to_lowercase();
        let cleaned_before = near_before
            .trim_end()
            .trim_end_matches(['#', ':', '-', '.'])
            .trim_end();
        let cleaned_before = cleaned_before
            .strip_suffix("is")
            .or_else(|| cleaned_before.strip_suffix("no"))
            .or_else(|| cleaned_before.strip_suffix("number"))
            .map(str::trim_end)
            .unwrap_or(cleaned_before);
        if ends_with_word(cleaned_before, neg) || near_before.trim_end().ends_with(neg) {
            // Make sure there isn't a closer positive OTP keyword right between the negative word and the candidate!
            let (kw_bonus, kw_dist) = nearest_keyword_bonus(start, end, keywords);
            if kw_bonus == 0 || kw_dist > 14 {
                return true;
            }
        }
    }

    // 8. Measurement units immediately after a number (`1000 ms`, `3000 px`, `1024 mb`, `5000 km`)
    const UNITS: &[&str] = &[
        "px", "em", "rem", "dp", "sp", "pt", "ms", "kb", "mb", "gb", "tb", "mhz", "ghz", "kg",
        "lbs", "km", "mi", "ft", "cm", "mm", "mah", "watts", "rpm", "fps", "hz", "items", "files",
        "bytes", "users", "days", "weeks", "months", "years",
    ];
    for unit in UNITS {
        if starts_with_word(after_trim, unit) {
            return true;
        }
    }

    // 9. Duration hints ("valid for 10 minutes", "expires in 120 seconds") — avoid capturing duration digits
    starts_with_word(after_trim, "minute")
        || starts_with_word(after_trim, "minutes")
        || starts_with_word(after_trim, "min")
        || starts_with_word(after_trim, "mins")
        || starts_with_word(after_trim, "second")
        || starts_with_word(after_trim, "seconds")
        || starts_with_word(after_trim, "sec")
        || starts_with_word(after_trim, "secs")
        || starts_with_word(after_trim, "hour")
        || starts_with_word(after_trim, "hours")
}

fn is_inside_url_token(text: &str, start: usize, end: usize) -> bool {
    let token_start = text[..start]
        .rfind(char::is_whitespace)
        .map(|i| i + 1)
        .unwrap_or(0);
    let token_end = text[end..]
        .find(char::is_whitespace)
        .map(|i| end + i)
        .unwrap_or(text.len());
    let token = &text[token_start..token_end].to_ascii_lowercase();
    token.starts_with("http://")
        || token.starts_with("https://")
        || token.starts_with("ftp://")
        || token.starts_with("mailto:")
        || token.starts_with("tel:")
}

fn is_part_of_phone_number(
    text: &str,
    start: usize,
    end: usize,
    raw: &str,
) -> bool {
    let before = slice_before_chars(text, start, 16);
    let after = slice_after_chars(text, end, 16);

    // Preceded by area code like `(555) ` or `555-` or `+1-`
    let b_trim = before.trim_end();
    if b_trim.ends_with(')') && b_trim.contains('(') {
        return true;
    }
    // Check `(\d{3}) \d{3}-\d{4}` or `\d{3}-\d{3}-\d{4}` or `+1 555 123 4567`
    if let Some(prev_non_sep) = b_trim.strip_suffix('-').or_else(|| b_trim.strip_suffix('.')) {
        if prev_non_sep.chars().next_back().is_some_and(|c| c.is_ascii_digit()) {
            return true;
        }
    }
    let a_trim = after.trim_start();
    if let Some(next_non_sep) = a_trim.strip_prefix('-').or_else(|| a_trim.strip_prefix('.')) {
        if next_non_sep.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return true;
        }
    }

    // Standalone 3-digit area code + 3-digit + 4-digit across spaces like `+1 555 123 4567`
    let window_start = start.saturating_sub(14);
    let mut ws = window_start;
    while ws > 0 && !text.is_char_boundary(ws) {
        ws -= 1;
    }
    let mut we = (end + 14).min(text.len());
    while we < text.len() && !text.is_char_boundary(we) {
        we += 1;
    }
    let local_window = &text[ws..we];
    static RE_PHONE_WIN: OnceLock<Regex> = OnceLock::new();
    let re_phone = RE_PHONE_WIN.get_or_init(|| {
        Regex::new(r"(?:\+\d{1,3}[\s.-]?)?(?:\(\d{3}\)|\b\d{3})[\s.-]\d{3}[\s.-]\d{4}\b")
            .expect("valid phone regex")
    });
    if let Some(pm) = re_phone.find(local_window) {
        let pm_abs_start = ws + pm.start();
        let pm_abs_end = ws + pm.end();
        if start >= pm_abs_start && end <= pm_abs_end {
            return true;
        }
    }

    // 7-8 digits starting with typical phone context words
    if raw.len() >= 7 {
        let low_before = slice_before_chars(text, start, 24).to_lowercase();
        if low_before.contains("call ")
            || low_before.contains("phone")
            || low_before.contains("tel")
            || low_before.contains("whatsapp +")
            || low_before.contains("contact ")
        {
            return true;
        }
    }

    false
}

fn is_postal_code_context(before_trim: &str, after_trim: &str, raw: &str) -> bool {
    if before_trim.ends_with("zip")
        || before_trim.ends_with("zip:")
        || before_trim.ends_with("zip code")
        || before_trim.ends_with("postal")
        || before_trim.ends_with("postal code")
        || before_trim.ends_with("postcode")
    {
        return true;
    }
    // US 5-digit ZIP preceded by two-letter state code and comma/space, e.g. "San Francisco, CA 94105"
    if raw.len() == 5 && raw.chars().all(|c| c.is_ascii_digit()) {
        if let Some(last_word) = before_trim.split_whitespace().last() {
            let state = last_word.trim_matches(',');
            if is_us_state_abbrev(state) {
                return true;
            }
        }
        // ZIP+4: `94105-1234`
        if after_trim.starts_with('-')
            && after_trim[1..].chars().take(4).all(|c| c.is_ascii_digit())
            && after_trim[1..].len() >= 4
        {
            return true;
        }
    }
    false
}

fn is_us_state_abbrev(s: &str) -> bool {
    matches!(
        s,
        "al" | "ak"
            | "az"
            | "ar"
            | "ca"
            | "co"
            | "ct"
            | "de"
            | "fl"
            | "ga"
            | "hi"
            | "id"
            | "il"
            | "in"
            | "ia"
            | "ks"
            | "ky"
            | "la"
            | "me"
            | "md"
            | "ma"
            | "mi"
            | "mn"
            | "ms"
            | "mo"
            | "mt"
            | "ne"
            | "nv"
            | "nh"
            | "nj"
            | "nm"
            | "ny"
            | "nc"
            | "nd"
            | "oh"
            | "ok"
            | "or"
            | "pa"
            | "ri"
            | "sc"
            | "sd"
            | "tn"
            | "tx"
            | "ut"
            | "vt"
            | "va"
            | "wa"
            | "wv"
            | "wi"
            | "wy"
            | "dc"
    )
}

fn ends_with_word(haystack: &str, word: &str) -> bool {
    if let Some(prefix) = haystack.strip_suffix(word) {
        prefix.is_empty()
            || !prefix
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric())
    } else {
        false
    }
}

fn starts_with_word(haystack: &str, word: &str) -> bool {
    if let Some(rest) = haystack.strip_prefix(word) {
        rest.is_empty() || !rest.chars().next().is_some_and(|c| c.is_alphanumeric())
    } else {
        false
    }
}

fn slice_before_chars(s: &str, byte_idx: usize, max_chars: usize) -> &str {
    let prefix = &s[..byte_idx.min(s.len())];
    let start = prefix
        .char_indices()
        .rev()
        .nth(max_chars.saturating_sub(1))
        .map(|(i, _)| i)
        .unwrap_or(0);
    &prefix[start..]
}

fn slice_after_chars(s: &str, byte_idx: usize, max_chars: usize) -> &str {
    let suffix = &s[byte_idx.min(s.len())..];
    let end = suffix
        .char_indices()
        .nth(max_chars)
        .map(|(i, _)| i)
        .unwrap_or(suffix.len());
    &suffix[..end]
}

/// Parses expiry hints like `"valid for 10 minutes"`, `"expires in 2 min"`, `"90 seconds"`,
/// `"válido por 5 minutos"`, `"5分钟"`, etc., clamped to `60..=3600` seconds.
pub fn parse_expiry_hint_secs(text: &str) -> Option<u64> {
    static RE_EXPIRY_LATIN: OnceLock<Regex> = OnceLock::new();
    static RE_EXPIRY_CJK: OnceLock<Regex> = OnceLock::new();

    let re_latin = RE_EXPIRY_LATIN.get_or_init(|| {
        Regex::new(
            r"(?i)(?:valid\s+for|expires?\s+in|good\s+for|for\s+the\s+next|within|válid[oa]\s+por|expira\s+en|valide\s+pendant|expire\s+dans|gültig\s+für|gueltig\s+fuer|läuft\s+in|in)\s+(\d{1,4})\s*(seconds?|secs?|sec|s|minutes?|mins?|min|m|hours?|hrs?|hr|h|minutos?|segundos?|secondes?|minuten?|sekunden?)\b",
        )
        .expect("valid expiry regex")
    });
    if let Some(caps) = re_latin.captures(text) {
        let amount: u64 = caps.get(1)?.as_str().parse().ok()?;
        let unit = caps.get(2)?.as_str().to_ascii_lowercase();
        let secs = if unit.starts_with('h') {
            amount.saturating_mul(3600)
        } else if unit.starts_with('m') {
            amount.saturating_mul(60)
        } else {
            amount
        };
        if secs > 0 {
            return Some(secs.clamp(MIN_OTP_TTL_SECS, MAX_OTP_TTL_SECS));
        }
    }

    // Standalone `"90 seconds"` / `"5 minutes"` near expire/valid wording
    static RE_EXPIRY_LOOSE: OnceLock<Regex> = OnceLock::new();
    let re_loose = RE_EXPIRY_LOOSE.get_or_init(|| {
        Regex::new(r"(?i)\b(\d{1,4})\s*(seconds?|secs?|minutes?|mins?|hours?|hrs?)\b")
            .expect("valid loose expiry regex")
    });
    let low = text.to_lowercase();
    if low.contains("expir") || low.contains("valid") || low.contains("timeout") {
        if let Some(caps) = re_loose.captures(text) {
            let amount: u64 = caps.get(1)?.as_str().parse().ok()?;
            let unit = caps.get(2)?.as_str().to_ascii_lowercase();
            let secs = if unit.starts_with('h') {
                amount.saturating_mul(3600)
            } else if unit.starts_with('m') {
                amount.saturating_mul(60)
            } else {
                amount
            };
            if secs > 0 {
                return Some(secs.clamp(MIN_OTP_TTL_SECS, MAX_OTP_TTL_SECS));
            }
        }
    }

    let re_cjk = RE_EXPIRY_CJK.get_or_init(|| {
        Regex::new(r"(\d{1,3})\s*(分钟|分鐘|分|秒|분|초)").expect("valid cjk expiry regex")
    });
    if let Some(caps) = re_cjk.captures(text) {
        let amount: u64 = caps.get(1)?.as_str().parse().ok()?;
        let unit = caps.get(2)?.as_str();
        let secs = match unit {
            "秒" | "초" => amount,
            _ => amount.saturating_mul(60),
        };
        if secs > 0 {
            return Some(secs.clamp(MIN_OTP_TTL_SECS, MAX_OTP_TTL_SECS));
        }
    }

    None
}

const KNOWN_SERVICES: &[(&str, &str, &str)] = &[
    ("github", "GitHub", "github.com"),
    ("google", "Google", "google.com"),
    ("apple", "Apple", "apple.com"),
    ("icloud", "Apple", "icloud.com"),
    ("microsoft", "Microsoft", "microsoft.com"),
    ("amazon", "Amazon", "amazon.com"),
    ("aws", "AWS", "aws.amazon.com"),
    ("chase", "Chase", "chase.com"),
    ("bank of america", "Bank of America", "bankofamerica.com"),
    ("wells fargo", "Wells Fargo", "wellsfargo.com"),
    ("citibank", "Citi", "citi.com"),
    ("paypal", "PayPal", "paypal.com"),
    ("stripe", "Stripe", "stripe.com"),
    ("slack", "Slack", "slack.com"),
    ("discord", "Discord", "discord.com"),
    ("steam", "Steam", "steampowered.com"),
    ("coinbase", "Coinbase", "coinbase.com"),
    ("cloudflare", "Cloudflare", "cloudflare.com"),
    ("openai", "OpenAI", "openai.com"),
    ("anthropic", "Anthropic", "anthropic.com"),
    ("whatsapp", "WhatsApp", "whatsapp.com"),
    ("telegram", "Telegram", "telegram.org"),
    ("signal", "Signal", "signal.org"),
    ("instagram", "Instagram", "instagram.com"),
    ("facebook", "Facebook", "facebook.com"),
    ("linkedin", "LinkedIn", "linkedin.com"),
    ("dropbox", "Dropbox", "dropbox.com"),
    ("notion", "Notion", "notion.so"),
    ("linear", "Linear", "linear.app"),
    ("figma", "Figma", "figma.com"),
    ("vercel", "Vercel", "vercel.com"),
    ("uber", "Uber", "uber.com"),
    ("airbnb", "Airbnb", "airbnb.com"),
    ("netflix", "Netflix", "netflix.com"),
    ("spotify", "Spotify", "spotify.com"),
    ("zoom", "Zoom", "zoom.us"),
    ("okta", "Okta", "okta.com"),
    ("auth0", "Auth0", "auth0.com"),
    ("twilio", "Twilio", "twilio.com"),
    ("bitbucket", "Bitbucket", "bitbucket.org"),
    ("gitlab", "GitLab", "gitlab.com"),
    ("npmjs", "npm", "npmjs.com"),
    ("shopify", "Shopify", "shopify.com"),
    ("wise", "Wise", "wise.com"),
    ("revolut", "Revolut", "revolut.com"),
    ("venmo", "Venmo", "venmo.com"),
    ("cash app", "Cash App", "cash.app"),
    ("robinhood", "Robinhood", "robinhood.com"),
    ("fidelity", "Fidelity", "fidelity.com"),
    ("schwab", "Charles Schwab", "schwab.com"),
];

fn infer_service_and_domain(
    input: &OtpCaptureInput,
    combined: &str,
    webotp_domain: Option<&str>,
) -> (Option<String>, Option<String>) {
    // 1. Domain hint: WebOTP > email sender domain > domain in text
    let mut domain_hint = webotp_domain.map(normalize_registrable_domain);

    if domain_hint.is_none() {
        if let Some(sender) = input.sender.as_deref() {
            if let Some(dom) = extract_email_domain(sender) {
                domain_hint = Some(normalize_registrable_domain(&dom));
            }
        }
    }

    if domain_hint.is_none() {
        if let Some(dom) = extract_domain_from_text(combined) {
            domain_hint = Some(normalize_registrable_domain(&dom));
        }
    }

    // 2. Service name: known service match from domain, sender, title, or text
    let haystack_parts = [
        domain_hint.as_deref().unwrap_or(""),
        input.sender.as_deref().unwrap_or(""),
        input.title.as_deref().unwrap_or(""),
        combined,
    ]
    .join(" ")
    .to_lowercase();

    for &(needle, display, default_dom) in KNOWN_SERVICES {
        if matches_brand_word(&haystack_parts, needle) {
            let final_domain = domain_hint.or_else(|| Some(default_dom.to_string()));
            return (Some(display.to_string()), final_domain);
        }
    }

    // 3. Derive readable service name from domain hint
    if let Some(ref dom) = domain_hint {
        if let Some(label) = brand_from_domain(dom) {
            return (Some(label), domain_hint);
        }
    }

    // 4. Phrase extraction from message text (e.g. "Your AcmeCorp verification code is ...")
    if let Some(service) = extract_service_phrase(combined) {
        return (Some(service), domain_hint);
    }

    // 5. Fallback to non-generic sender / title / app name
    for cand in [
        input.sender.as_deref(),
        input.title.as_deref(),
        input.app_name.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(clean) = clean_non_generic_service(cand) {
            return (Some(clean), domain_hint);
        }
    }

    (None, domain_hint)
}

fn matches_brand_word(haystack: &str, needle: &str) -> bool {
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(needle) {
        let abs = start + pos;
        let end = abs + needle.len();
        let left_ok = abs == 0 || !haystack.as_bytes()[abs - 1].is_ascii_alphanumeric();
        let right_ok = end >= haystack.len() || !haystack.as_bytes()[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = end;
    }
    false
}

fn extract_email_domain(sender: &str) -> Option<String> {
    static RE_EMAIL_DOM: OnceLock<Regex> = OnceLock::new();
    let re = RE_EMAIL_DOM.get_or_init(|| {
        Regex::new(r"[A-Za-z0-9._%+-]+@([A-Za-z0-9.-]+\.[A-Za-z]{2,})").expect("valid email regex")
    });
    re.captures(sender)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_ascii_lowercase())
}

fn extract_domain_from_text(text: &str) -> Option<String> {
    static RE_DOM: OnceLock<Regex> = OnceLock::new();
    let re = RE_DOM.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:https?://)?([a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\.[a-z0-9-]+)*\.(?:com|org|net|io|co|app|dev|ai|edu|gov|bank|us|uk|ca|au|de|fr|jp|in|so))\b",
        )
        .expect("valid domain regex")
    });
    re.captures(text)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_ascii_lowercase())
}

fn normalize_registrable_domain(raw: &str) -> String {
    let clean = raw.trim().trim_start_matches('.').to_ascii_lowercase();
    let parts: Vec<&str> = clean.split('.').collect();
    if parts.len() <= 2 {
        return clean;
    }
    // Strip common transactional subdomains (accounts., mail., auth., noreply., notify., em., mg., id.)
    let stripped = match parts.first().copied() {
        Some(
            "mail" | "email" | "noreply" | "no-reply" | "notify" | "notifications" | "auth"
            | "accounts" | "account" | "login" | "signin" | "sso" | "id" | "mg" | "em"
            | "updates" | "security" | "verify" | "www" | "m" | "app",
        ) => parts[1..].join("."),
        _ => clean,
    };
    stripped
}

fn brand_from_domain(domain: &str) -> Option<String> {
    let parts: Vec<&str> = domain.split('.').collect();
    let label = if parts.len() >= 3
        && matches!(parts[parts.len() - 2], "co" | "com" | "org" | "net" | "gov")
    {
        parts[parts.len() - 3]
    } else if parts.len() >= 2 {
        parts[parts.len() - 2]
    } else {
        return None;
    };
    if label.len() < 2 || matches!(label, "gmail" | "outlook" | "yahoo" | "icloud" | "mail") {
        return None;
    }
    let mut chars = label.chars();
    let first = chars.next()?.to_ascii_uppercase();
    Some(format!("{first}{}", chars.as_str()))
}

fn extract_service_phrase(text: &str) -> Option<String> {
    static RE_PHRASE: OnceLock<Regex> = OnceLock::new();
    let re = RE_PHRASE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:your|for)\s+([A-Z][A-Za-z0-9&._-]{1,24}(?:\s+[A-Z][A-Za-z0-9&._-]{1,20})?)\s+(?:verification|security|login|sign-in|one-time|confirmation|auth|otp)\s+(?:code|passcode|password|pin)\b",
        )
        .expect("valid service phrase regex")
    });
    let caps = re.captures(text)?;
    let cand = caps.get(1)?.as_str().trim();
    clean_non_generic_service(cand)
}

fn clean_non_generic_service(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 48 {
        return None;
    }
    // Strip email angle brackets: `"GitHub <noreply@github.com>"` -> `"GitHub"`
    let display = if let Some((name, _)) = trimmed.split_once('<') {
        let n = name.trim().trim_matches('"').trim();
        if !n.is_empty() {
            n
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    // Skip raw phone numbers / shortcodes
    let digit_count = display.chars().filter(|c| c.is_ascii_digit()).count();
    let alpha_count = display.chars().filter(|c| c.is_alphabetic()).count();
    if alpha_count < 2 || digit_count > alpha_count {
        return None;
    }
    let low = display.to_lowercase();
    if matches!(
        low.as_str(),
        "messages"
            | "sms"
            | "mail"
            | "email"
            | "notifications"
            | "notification"
            | "clipboard"
            | "unisync"
            | "unisync-cli"
            | "chrome"
            | "safari"
            | "firefox"
            | "edge"
            | "your"
            | "this"
            | "new"
            | "account"
            | "login"
            | "verification"
            | "security"
    ) {
        return None;
    }
    Some(display.to_string())
}

/// Builds a short, privacy-safe sender label (never includes the message body or OTP digits).
fn build_safe_sender_label(
    input: &OtpCaptureInput,
    service_name: Option<&str>,
    normalized_code: &str,
) -> Option<String> {
    let raw_candidate = input
        .sender
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(service_name)
        .or_else(|| {
            input
                .app_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })?;

    // Single line, bounded to 64 chars
    let single_line: String = raw_candidate
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .chars()
        .take(64)
        .collect();
    if single_line.is_empty() {
        return None;
    }
    // Safety guard: never echo the OTP code itself inside sender_label
    if !normalized_code.is_empty() && single_line.contains(normalized_code) {
        return service_name.map(str::to_string);
    }
    Some(single_line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verification_context_uses_original_unicode_offsets() {
        let cfg = OtpConfig::default();
        for text in [
            "İstanbul — 验证码：482910",
            "ẞ und K — verification code: 482910",
            "İ code：482910",
            "İ：482910",
        ] {
            let _ = extract_otp(&sms(text), &cfg);
        }
        let otp = extract_otp(&sms("İstanbul — 验证码：482910"), &cfg).expect("labeled code");
        assert_eq!(otp.normalized_code, "482910");
    }

    #[test]
    fn expiry_requires_an_explicit_verification_label() {
        for text in [
            "Confirmation number: 482910",
            "Error code: 482910",
            "the OTP library has 482910 downloads",
            "482910",
        ] {
            assert!(!has_explicit_code_context(text, "482910"));
        }
        assert!(has_explicit_code_context("Your verification code is 482910.", "482910"));
        assert!(has_explicit_code_context("验证码：482910", "482910"));
        assert!(!has_explicit_code_context("verification code: 4829100", "482910"));
    }

    fn sms(text: &str) -> OtpCaptureInput {
        OtpCaptureInput {
            raw_text: text.into(),
            title: None,
            sender: None,
            app_id: None,
            app_name: Some("Messages".into()),
            channel: OtpChannel::Sms,
            received_at_ms: 1_735_000_000_000,
        }
    }

    #[test]
    fn extracts_webotp_prefixed_hyphenated_spaced_and_alphanumeric_codes() {
        let cfg = OtpConfig::default();

        // WebOTP standard
        let mut webotp = sms("Your GitHub code is 482910.\n\n@github.com #482910");
        webotp.sender = Some("GitHub".into());
        let res = extract_otp(&webotp, &cfg).expect("webotp");
        assert_eq!(res.code, "482910");
        assert_eq!(res.normalized_code, "482910");
        assert_eq!(res.otp_info.domain_hint.as_deref(), Some("github.com"));
        assert_eq!(res.otp_info.service_name.as_deref(), Some("GitHub"));
        assert_eq!(res.otp_info.confidence, 99);

        // Prefixed Google code
        let g = sms("G-482910 is your Google verification code.");
        let res = extract_otp(&g, &cfg).expect("google prefixed");
        assert_eq!(res.code, "G-482910");
        assert_eq!(res.normalized_code, "482910");
        assert_eq!(res.otp_info.service_name.as_deref(), Some("Google"));

        // Prefixed WhatsApp code
        let wa = sms("Your WhatsApp code: WA-739201");
        let res = extract_otp(&wa, &cfg).expect("whatsapp prefixed");
        assert_eq!(res.code, "WA-739201");
        assert_eq!(res.normalized_code, "739201");
        assert_eq!(res.otp_info.service_name.as_deref(), Some("WhatsApp"));

        // Hyphenated & spaced codes
        let hyph = sms("Use security code 123-456 to sign in to Chase.");
        let res = extract_otp(&hyph, &cfg).expect("hyphenated");
        assert_eq!(res.code, "123-456");
        assert_eq!(res.normalized_code, "123456");
        assert_eq!(res.otp_info.service_name.as_deref(), Some("Chase"));

        let spaced = sms("Your verification code is 987 654. Valid for 10 minutes.");
        let res = extract_otp(&spaced, &cfg).expect("spaced");
        assert_eq!(res.code, "987 654");
        assert_eq!(res.normalized_code, "987654");
        assert_eq!(res.ttl_secs, 600);
        assert_eq!(res.expires_at_ms, 1_735_000_600_000);

        // Keyword-anchored alphanumeric code
        let alnum = sms("Your Stripe verification code is A7K9P2. Expires in 2 min.");
        let res = extract_otp(&alnum, &cfg).expect("alphanumeric");
        assert_eq!(res.code, "A7K9P2");
        assert_eq!(res.normalized_code, "A7K9P2");
        assert_eq!(res.ttl_secs, 120);
        assert_eq!(res.otp_info.service_name.as_deref(), Some("Stripe"));
    }

    #[test]
    fn extracts_multilingual_otps() {
        let cfg = OtpConfig::default();
        let samples = [
            ("Tu código de verificación es 519283. Válido por 5 minutos.", "519283", 300),
            ("Votre code de sécurité est 847291. Valide pendant 3 minutes.", "847291", 180),
            ("Ihr Bestätigungscode lautet 604812. Gültig für 2 Minuten.", "604812", 120),
            ("Seu código de verificação é 318495.", "318495", 300),
            ("認証コードは 741963 です。5分以内にご入力ください。", "741963", 300),
            ("您的验证码是 852741，5分钟内有效。", "852741", 300),
            ("[UniSync] 인증번호는 963258 입니다. 3분 내에 입력하세요.", "963258", 180),
            ("आपका सत्यापन कोड 412890 है।", "412890", 300),
            ("Tapai ko satyapan code 729104 ho.", "729104", 300),
        ];

        for (body, expected_code, expected_ttl) in samples {
            let res = extract_otp(&sms(body), &cfg)
                .unwrap_or_else(|| panic!("expected OTP extraction for: {body}"));
            assert_eq!(res.normalized_code, expected_code, "body={body}");
            assert_eq!(res.ttl_secs, expected_ttl, "body={body}");
        }
    }

    #[test]
    fn rejects_false_positives_strictly() {
        let cfg = OtpConfig::default();
        let non_otps = [
            "Call me at +1 415-555-1234 or (415) 555-9876",
            "Your total is $1,234.56 USD today",
            "Amount due: USD 1234",
            "Transfer of 4829 EUR completed",
            "Meeting scheduled for 2025-12-12 at 14:30",
            "Copyright © 2026 UniSync Contributors",
            "2026",
            "Ship to 123 Market St, San Francisco, CA 94105",
            "ZIP code 10001-4321",
            "Order #123456 has shipped!",
            "Invoice 482910 is ready to view",
            "Tracking number 987654 for your parcel",
            "Card ending in 4242 was charged $49.00",
            "#482910",
            "background-color: #482910;",
            "See https://github.com/org/repo/issues/482910 for details",
            "Port 8080 is already in use",
        ];

        for text in non_otps {
            let res = extract_otp(&sms(text), &cfg);
            assert!(
                res.is_none(),
                "expected false-positive rejection for {text:?}, got {res:?}"
            );
        }
    }

    #[test]
    fn expiry_parsing_clamps_to_safe_bounds() {
        assert_eq!(parse_expiry_hint_secs("Expires in 15 seconds"), Some(60));
        assert_eq!(parse_expiry_hint_secs("Expires in 90 seconds"), Some(90));
        assert_eq!(parse_expiry_hint_secs("Valid for 10 minutes"), Some(600));
        assert_eq!(parse_expiry_hint_secs("Valid for 24 hours"), Some(3600));
        assert_eq!(parse_expiry_hint_secs("No expiry mentioned here"), None);
    }

    #[test]
    fn respects_suppressions_allowlist_and_custom_rules_and_privacy_invariant() {
        let mut cfg = OtpConfig::default();
        cfg.suppressed_senders.push("SpamBank".into());
        cfg.suppressed_apps.push("com.spam.app".into());

        let mut suppressed = sms("Your verification code is 482910");
        suppressed.sender = Some("SpamBank Alerts".into());
        assert!(extract_otp(&suppressed, &cfg).is_none());

        let mut suppressed_app = sms("Your verification code is 482910");
        suppressed_app.app_id = Some("com.spam.app".into());
        assert!(extract_otp(&suppressed_app, &cfg).is_none());

        // Custom rule extraction (bounded regex, invalid regex ignored safely)
        cfg.custom_rules.push(CustomOtpRule {
            id: "bad".into(),
            name: "Broken".into(),
            pattern: "[unclosed".into(),
            service_hint: None,
            enabled: true,
        });
        cfg.custom_rules.push(CustomOtpRule {
            id: "corp".into(),
            name: "Corp VPN".into(),
            pattern: r"ACME-TOKEN:([A-Z0-9]{6})".into(),
            service_hint: Some("Acme VPN".into()),
            enabled: true,
        });
        let corp_input = sms("Internal alert ACME-TOKEN:K9X4M2 do not share this sensitive body");
        let res = extract_otp(&corp_input, &cfg).expect("custom rule match");
        assert_eq!(res.code, "K9X4M2");
        assert_eq!(res.otp_info.service_name.as_deref(), Some("Acme VPN"));
        // Privacy invariant: serialized ExtractedOtp never contains raw body text
        let serialized = serde_json::to_string(&res).unwrap();
        assert!(!serialized.contains("sensitive body"));
        assert!(!serialized.contains("Internal alert"));

        // Allowlist sender boosts terse code messages
        cfg.allowlist_senders.push("MyBank".into());
        let mut terse = sms("918273");
        terse.sender = Some("MyBank".into());
        let res = extract_otp(&terse, &cfg).expect("allowlisted terse OTP");
        assert_eq!(res.normalized_code, "918273");
        assert!(res.otp_info.confidence >= 80);
    }

    #[test]
    fn validate_otp_regex_matches_runtime_regex_builder_bounds_and_syntax() {
        // Valid Rust regex syntax (empirically verified against regex 1.13.2 / regex-syntax 0.8.12):
        // - `[a--b]` is valid character-class set difference in regex-syntax
        // - `(?i)code[:\s]+(\d{6})` is valid inline case-insensitive flag + capture group
        // - `(?P<otp_code>\d{6})`, `(?<otp_code>\d{6})`, and `(?P<otp.code>\d{6})` are all valid
        //   named capture groups in regex-syntax 0.8.12 ('.' is allowed as a non-leading char)
        let valid_patterns = [
            r"ACME-TOKEN:([A-Z0-9]{6})",
            r"(?i)code[:\s]+(\d{6})",
            r"(?P<otp_code>\d{6})",
            r"(?<otp_code>\d{6})",
            r"(?P<otp.code>\d{6})",
            r"[a--b](\d{6})",
            r"  (?i)otp[:\s-]*(\d{4,8})  ",
        ];
        for pat in valid_patterns {
            assert!(
                validate_otp_regex(pat).is_ok(),
                "expected valid Rust regex to be accepted: {pat:?} -> {:?}",
                validate_otp_regex(pat)
            );
        }

        // Invalid Rust regexes / unsupported PCRE features / bad group names / empty / overlong /
        // size-limit overflow (empirically verified against regex 1.13.2 / regex-syntax 0.8.12):
        let overlong = format!(r"(\d{{6}}){}", "a".repeat(MAX_CUSTOM_RULE_PATTERN_LEN));
        let padded = format!("{}a", " ".repeat(MAX_CUSTOM_RULE_PATTERN_LEN));
        assert!(validate_otp_regex(&padded[1..]).is_ok());
        let invalid_patterns: Vec<&str> = vec![
            &padded,
            "",
            "   \t\n  ",
            r"OTP\q(\d{6})",
            r"(?=123)\d{6}",
            r"(?!000)\d{6}",
            r"(?<=code )\d{6}",
            r"(\d{3})\1",
            r"(?P<otp-code>\d{6})",
            r"(?P<.otp>\d{6})",
            r"(?P<1otp>\d{6})",
            "[unclosed",
            r"(\d{6}",
            r"a{1000000}", // exceeds 1 MiB compiled size_limit
            &overlong,
        ];
        for pat in invalid_patterns {
            assert!(
                validate_otp_regex(pat).is_err(),
                "expected invalid/unsupported pattern to be rejected: {pat:?}"
            );
        }
    }
}
