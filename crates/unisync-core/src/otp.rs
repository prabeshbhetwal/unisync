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
use unisync_protocol::{OtpChannel, OtpInfo, PasteRecord, PasteType};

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
    let digits = ascii_decimal_digits(raw.trim());
    let numeric = digits
        .split_once('-')
        .filter(|(prefix, _)| known_otp_prefix(prefix))
        .map_or(digits.as_str(), |(_, rest)| rest);
    if numeric
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, ' ' | '-' | '\u{a0}' | '\u{202f}'))
    {
        return numeric.chars().filter(char::is_ascii_digit).collect();
    }
    digits
}

fn known_otp_prefix(prefix: &str) -> bool {
    matches!(
        prefix,
        "G" | "WA" | "FB" | "IG" | "MS" | "TW" | "GH" | "DC" | "AM" | "AP"
    )
}

fn ascii_decimal_digits(input: &str) -> String {
    static DECIMAL: OnceLock<Regex> = OnceLock::new();
    let decimal = DECIMAL.get_or_init(|| Regex::new(r"\A\p{Nd}\z").expect("decimal digit regex"));
    let is_decimal = |ch: char| decimal.is_match(ch.encode_utf8(&mut [0; 4]));
    input
        .chars()
        .map(|ch| {
            if ch.is_ascii() || !is_decimal(ch) {
                return ch;
            }
            // Unicode Nd contains contiguous groups of ten digits, ordered by value.
            let mut start = ch as u32;
            while start
                .checked_sub(1)
                .and_then(char::from_u32)
                .is_some_and(is_decimal)
            {
                start -= 1;
            }
            char::from(b'0' + ((ch as u32 - start) % 10) as u8)
        })
        .collect()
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
        let (inferred_service, domain_hint) = infer_service_and_domain(input, &combined, None);
        let service_name = service_hint.or(inferred_service);
        let sender_label = build_safe_sender_label(
            input,
            domain_hint.as_deref(),
            service_name.as_deref(),
            &normalized_code,
        );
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
            badge_expires_at_ms: None,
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
        let (service_name, domain_hint) = infer_service_and_domain(input, &combined, Some(&domain));
        let sender_label = build_safe_sender_label(
            input,
            domain_hint.as_deref(),
            service_name.as_deref(),
            &normalized_code,
        );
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
            badge_expires_at_ms: None,
        };
        return Some(ExtractedOtp {
            code,
            normalized_code,
            otp_info,
            ttl_secs,
            expires_at_ms,
        });
    }

    // Check the candidate against the wording that actually introduces or describes it.
    let clean_single = input.title.as_deref().unwrap_or_default().trim().is_empty()
        && is_clean_single_token_otp(input.raw_text.trim());
    let best = detect_code(&combined, allowlisted, clean_single)?;

    let (service_name, domain_hint) = infer_service_and_domain(input, &combined, None);
    let sender_label = build_safe_sender_label(
        input,
        domain_hint.as_deref(),
        service_name.as_deref(),
        &best.normalized,
    );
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
        badge_expires_at_ms: None,
    };

    Some(ExtractedOtp {
        code: best.code,
        normalized_code: best.normalized,
        otp_info,
        ttl_secs,
        expires_at_ms,
    })
}

/// The one-time code in copied text. A copied number can be ordinary clipboard data, and a copied
/// note may contain a real code, so the text is kept and only the code badge expires.
pub fn clipboard_otp(input: &OtpCaptureInput, config: &OtpConfig) -> Option<OtpInfo> {
    let mut found = extract_otp(input, config)?;
    let confident = found.otp_info.confidence >= 85
        && has_explicit_code_context(&input.raw_text, &found.code);
    if !confident && !is_clean_single_token_otp(&input.raw_text) {
        return None;
    }
    found.otp_info.badge_expires_at_ms = Some(found.expires_at_ms);
    Some(found.otp_info)
}

pub(crate) fn has_explicit_code_context(text: &str, code: &str) -> bool {
    let text = build_bounded_text(None, text);
    let expected = normalize_otp_code(code);
    !expected.is_empty()
        && (match_web_otp(&text)
            .is_some_and(|(_, candidate)| normalize_otp_code(&candidate) == expected)
            || detect_code(&text, false, false)
                .is_some_and(|candidate| candidate.normalized == expected))
}

pub(crate) fn clipboard_otp_has_other_content(record: &PasteRecord) -> bool {
    record.otp_info.as_ref().is_some_and(|otp| {
        otp.channel == OtpChannel::Clipboard
            && !matches!(record.representations.as_slice(), [rep]
                if rep.rep_type == PasteType::Text
                    && rep.inline_data.as_deref()
                        .and_then(|bytes| std::str::from_utf8(bytes).ok())
                        .is_some_and(|text| text.trim() == otp.code))
    })
}

pub(crate) fn protect_clipboard_otp(record: &mut PasteRecord) {
    if !clipboard_otp_has_other_content(record) {
        return;
    }
    if let (Some(deadline), Some(otp)) = (record.expires_at_ms.take(), record.otp_info.as_mut()) {
        otp.badge_expires_at_ms = Some(deadline);
    }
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
    [input.app_id.as_deref(), input.app_name.as_deref()]
        .into_iter()
        .flatten()
        .any(|value| label_in_list(value, &config.suppressed_apps))
}

fn is_suppressed_sender(input: &OtpCaptureInput, config: &OtpConfig) -> bool {
    input
        .sender
        .as_deref()
        .is_some_and(|value| label_in_list(value, &config.suppressed_senders))
}

fn sender_label_suppressed(label: Option<&str>, config: &OtpConfig) -> bool {
    label.is_some_and(|value| label_in_list(value, &config.suppressed_senders))
}

fn label_in_list(label: &str, list: &[String]) -> bool {
    let label = label.trim().to_lowercase();
    !label.is_empty() && list.iter().any(|item| item.trim().to_lowercase() == label)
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
            r"^@([a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?(?:\.[a-zA-Z0-9-]+)+)[ \t]+#([A-Za-z0-9][A-Za-z0-9-]{2,11})(?:[ \t]+@[a-zA-Z0-9.-]+)?$",
        )
        .expect("valid webotp regex")
    });
    let last_line = text.lines().rev().find(|line| !line.trim().is_empty())?;
    let caps = re.captures(last_line.trim())?;
    let domain = caps.get(1)?.as_str().to_ascii_lowercase();
    let code = caps.get(2)?.as_str().to_string();
    let norm = normalize_otp_code(&code);
    ((4..=10).contains(&norm.len()) && norm.chars().any(|c| c.is_ascii_digit()))
        .then_some((domain, code))
}

struct Candidate {
    code: String,
    normalized: String,
    confidence: u8,
}

// An explicit verification label can introduce a code anywhere in a message.
// Generic labels require a sentence boundary or "your", and sign-in commands
// require a purpose after the code.
const VERIFICATION_LABEL: &str = concat!(
    r"\b(?:verification code|security code|authentication code|confirmation code|access code|steam guard code|(?:login|sign[ -]?in|auth|temporary) (?:code|key)|one[ -]time (?:password|passcode|code)|passcode|otp|[2m]fa|tan)\b",
    r"|\b(?:c[oó]digo de (?:verificaci[oó]n|verifica[cç][aã]o|seguridad|seguran[cç]a|confirma[cç][aã]o|acceso|acesso|inicio de sesi[oó]n)|senha de uso [uú]nico|contrase[nñ]a de un solo uso|clave temporal)\b",
    r"|\b(?:code (?:de v[eé]rification|de s[eé]curit[eé]|de confirmation|[aà] usage unique)|mot de passe [aà] usage unique)\b",
    r"|\b(?:best(?:ä|ae)tigungscode|sicherheitscode|verifizierungscode|einmal(?:passwort|code)|anmeldecode|pr(?:ü|ue)fcode|freischaltcode)\b",
    r"|\b(?:codice (?:di verifica|di sicurezza|di accesso)|kod (?:weryfikacyjny|potwierdzaj[aą]cy|do logowania)|do[gğ]rulama kod(?:unuz|u)|giri[şs] kod(?:unuz|u))\b",
    r"|(?:код (?:подтверждения|проверки|безопасности|входа|для входа)|رمز (?:التحقق|التأكيد|الدخول|المصادقة)|mã (?:xác minh|xác thực|bảo mật|đăng nhập)|যাচাইকরণ কোড|যাচাই কোড|নিরাপত্তা কোড|ওটিপি)",
    r"|(?:ओटीपी|सत्यापन कोड|सुरक्षा कोड|प्रमाणीकरण कोड|satyapan code|suraksha code|pramanikaran code)",
    r"|(?:認証コード|確認コード|セキュリティコード|ワンタイムパスワード|ログインコード|パスコード|認証番号|確認番号|暗証番号)",
    r"|(?:验证码|驗證碼|安全码|安全碼|校验码|校驗碼|动态密码|動態密碼|确认码|確認碼|登录码|登錄碼|一次性密码|一次性密碼)",
    r"|(?:인증번호|인증 코드|인증코드|보안코드|확인코드|일회용 비밀번호|로그인 코드)",
);
const CODE_GLUE: &str = r"(?:[ \t]+(?:for (?:your |the )?[\p{L}\p{N}'-]+(?: [\p{L}\p{N}'-]+){0,4}))?(?:[ \t]*(?:is\b|es\b|est\b|lauten?\b|lautet\b|ist\b|[ée]\b|è\b|jest\b|to\b|wynosi\b|это\b|(?:của bạn )?là\b|هو|الخاص بك هو|হলো|হল|是|为|為|は|는|은|[:：=—]))?[\s:：=]*\z";

fn detect_code(text: &str, allowlisted: bool, clean_single: bool) -> Option<Candidate> {
    static TOKEN: OnceLock<Regex> = OnceLock::new();
    static LABEL_BEFORE: OnceLock<Regex> = OnceLock::new();
    static GENERIC_BEFORE: OnceLock<Regex> = OnceLock::new();
    static LABEL_AFTER: OnceLock<Regex> = OnceLock::new();
    static ENTER_BEFORE: OnceLock<Regex> = OnceLock::new();
    static SIGN_IN_AFTER: OnceLock<Regex> = OnceLock::new();
    static NEGATIVE_BEFORE: OnceLock<Regex> = OnceLock::new();
    static NEGATIVE_AFTER: OnceLock<Regex> = OnceLock::new();
    static DATE: OnceLock<Regex> = OnceLock::new();

    let token = TOKEN.get_or_init(|| {
        Regex::new(
            r"\p{Nd}{2,4}(?:[ \u{a0}\u{202f}-]\p{Nd}{2,4})+|[A-Za-z\p{Nd}]+(?:-[A-Za-z\p{Nd}]+)*",
        )
        .expect("OTP token regex")
    });
    let label_before = LABEL_BEFORE.get_or_init(|| {
        Regex::new(&format!(r"(?i)(?:{VERIFICATION_LABEL}){CODE_GLUE}"))
            .expect("verification label regex")
    });
    let generic_before = GENERIC_BEFORE.get_or_init(|| Regex::new(
        r"(?im)(?:(?:^|[.!?។][ \t]+)[ \t]*(?:code|pin)|\byour[ \t]+(?:[\p{L}\p{N}'-]+[ \t]+){0,4}(?:code|pin))(?:[ \t]+is\b)?[\s:：=]*\z",
    ).expect("generic code label regex"));
    let label_after = LABEL_AFTER.get_or_init(|| Regex::new(
        r"(?i)\A[ \t]+is[ \t]+(?:your|the)[ \t]+(?:[\p{L}\p{N}'-]+[ \t]+){0,4}(?:code|login key|passcode|otp|pin)\b",
    ).expect("reverse code label regex"));
    let enter_before = ENTER_BEFORE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:enter|type|use)[ \t]+(?:code[ \t]+)?\z")
            .expect("sign-in command regex")
    });
    let sign_in_after = SIGN_IN_AFTER.get_or_init(|| {
        Regex::new(r"(?i)\A[ \t]+(?:to[ \t]+(?:log[ -]?in|sign[ -]?in|verify|authenticate)\b|as[ \t]+(?:your[ \t]+)?(?:[\p{L}'-]+[ \t]+){0,3}(?:verification|security|authentication|sign[ -]?in|login)[ \t]+code\b)")
            .expect("sign-in purpose regex")
    });
    static CODE_ON_NEXT_LINE: OnceLock<Regex> = OnceLock::new();
    let code_on_next_line = CODE_ON_NEXT_LINE.get_or_init(|| {
        Regex::new(&format!(r"(?i)(?:\b(?:enter|type|use)[ \t]+this[ \t]+code|(?:{VERIFICATION_LABEL})[ \t]+is[ \t]+below|\b(?:enter|type|use)[ \t]+the[ \t]+(?:verification[ \t]+code[ \t]+below|following[ \t]+code)[ \t]+to[ \t]+(?:sign[ -]?in|log[ -]?in|authenticate))[ \t]*[.:：]?[ \t]*\r?\n\s*\z"))
            .expect("next-line code regex")
    });
    let negative_before = NEGATIVE_BEFORE.get_or_init(|| Regex::new(
        r"(?i)\b(?:error|exit|result|debug|status|http|zip|postal|pin code|postcode|coupon|discount|promo(?:tional)?|voucher|gift card|reference|tracking|confirmation number|order|invoice|booking|customer|account number|case|ticket|product|price|meeting|conference|door|gate|garage|building|wi[ -]?fi)\b(?:[ \t]+(?:access|security|code|confirmation|passcode|pin|number|id|is|no[.]?)){0,4}[\s:#=：-]*\z",
    ).expect("non-OTP label regex"));
    let negative_after = NEGATIVE_AFTER.get_or_init(|| Regex::new(
        r"(?i)\A(?:[.,]\p{Nd}|[ \t]*(?:[%$£€]|(?:lines?|chars?|characters?|downloads?|usd|eur|gbp|inr|npr|aud|cad|rs\.?|mins?|minutes?|hours?|secs?|seconds?|deposited|off|at checkout)\b))",
    ).expect("non-OTP suffix regex"));
    let date = DATE.get_or_init(|| Regex::new(r"\A\d{4}-\d{2}-\d{2}\z").expect("date regex"));
    let mut best: Option<Candidate> = None;
    for matched in token.find_iter(text) {
        let raw = matched.as_str();
        if raw.len() < 4
            || !raw.chars().any(|ch| ch.is_numeric())
                && !raw.bytes().all(|ch| ch.is_ascii_uppercase())
        {
            continue;
        }
        let before = &text[..matched.start()];
        let after = &text[matched.end()..];
        let left = before.chars().next_back();
        let right = after.chars().next();
        let attached = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '@' | '-' | '\\');
        if left.is_some_and(|c| attached(c) || matches!(c, '#' | '$' | '£' | '€' | '/' | '+'))
            || right.is_some_and(attached)
            || (right == Some('/') && !after.starts_with("/-"))
            || negative_before.is_match(before)
            || negative_after.is_match(after)
            || date.is_match(raw)
        {
            continue;
        }
        let strong = label_before.is_match(before)
            || code_on_next_line.is_match(before)
                && after
                    .lines()
                    .next()
                    .is_none_or(|line| line.trim().is_empty());
        let anchored = strong
            || generic_before.is_match(before)
            || label_after.is_match(after)
            || (enter_before.is_match(before) && sign_in_after.is_match(after));
        let standalone = before.trim().is_empty() && after.trim().is_empty();
        if !(anchored || standalone && (clean_single || allowlisted)) {
            continue;
        }

        let code = ascii_decimal_digits(raw);
        let normalized = normalize_otp_code(&code);
        let compact_len = normalized.chars().filter(|&ch| ch != '-').count();
        let numeric = normalized.bytes().all(|b| b.is_ascii_digit());
        let has_digit = normalized.bytes().any(|b| b.is_ascii_digit());
        let letters_only = normalized.bytes().all(|b| b.is_ascii_uppercase());
        let supported = if numeric {
            (4..=8).contains(&compact_len)
        } else if has_digit {
            anchored
                && (5..=12).contains(&compact_len)
                && !is_quantity_or_technical_token(&normalized)
        } else {
            strong
                && letters_only
                && (6..=10).contains(&compact_len)
                && !matches!(
                    normalized.as_str(),
                    "PLEASE"
                        | "IGNORE"
                        | "SUBMIT"
                        | "EXPIRES"
                        | "CONFIRM"
                        | "SECURITY"
                        | "PASSWORD"
                        | "REQUIRED"
                        | "VERIFICATION"
                )
        };
        if !supported {
            continue;
        }
        let confidence = if strong {
            97
        } else if anchored {
            91
        } else if allowlisted {
            82
        } else {
            76
        };
        if best
            .as_ref()
            .is_none_or(|previous| confidence > previous.confidence)
        {
            best = Some(Candidate {
                code,
                normalized,
                confidence,
            });
        }
    }
    best
}

fn is_quantity_or_technical_token(code: &str) -> bool {
    let lower = code.to_ascii_lowercase();
    [
        "sha", "md5", "aes", "utf", "http", "ipv", "cve-", "iso-", "rfc-",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
        || [
            "mins", "min", "secs", "sec", "hrs", "eur", "usd", "npr", "inr", "off",
        ]
        .iter()
        .any(|suffix| {
            lower
                .strip_suffix(suffix)
                .is_some_and(|value| !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()))
        })
}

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
    // The WebOTP origin or the sending domain can identify a service.
    let mut domain_hint = webotp_domain.map(normalize_registrable_domain);

    if domain_hint.is_none() {
        domain_hint = input
            .sender
            .as_deref()
            .and_then(extract_email_domain)
            .map(|domain| normalize_registrable_domain(&domain))
            .filter(|domain| brand_from_domain(domain).is_some());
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
            | "accounts" | "account" | "login" | "signin" | "sso" | "id" | "mg" | "em" | "updates"
            | "security" | "verify" | "www" | "m" | "app",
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

fn build_safe_sender_label(
    input: &OtpCaptureInput,
    domain: Option<&str>,
    service_name: Option<&str>,
    normalized_code: &str,
) -> Option<String> {
    let from_domain = input
        .sender
        .as_deref()
        .and_then(extract_email_domain)
        .map(|value| normalize_registrable_domain(&value));
    let named_sender_domain = domain.filter(|domain| from_domain.as_deref() == Some(*domain));
    [named_sender_domain, service_name, domain]
        .into_iter()
        .flatten()
        .find(|value| {
            !value.is_empty()
                && value.len() <= 64
                && !value.contains(normalized_code)
                && !value.chars().any(char::is_control)
        })
        .map(str::to_owned)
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
        assert!(has_explicit_code_context(
            "Your verification code is 482910.",
            "482910"
        ));
        assert!(has_explicit_code_context("验证码：482910", "482910"));
        assert!(!has_explicit_code_context(
            "verification code: 4829100",
            "482910"
        ));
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
            (
                "Tu código de verificación es 519283. Válido por 5 minutos.",
                "519283",
                300,
            ),
            (
                "Votre code de sécurité est 847291. Valide pendant 3 minutes.",
                "847291",
                180,
            ),
            (
                "Ihr Bestätigungscode lautet 604812. Gültig für 2 Minuten.",
                "604812",
                120,
            ),
            ("Seu código de verificação é 318495.", "318495", 300),
            (
                "認証コードは 741963 です。5分以内にご入力ください。",
                "741963",
                300,
            ),
            ("您的验证码是 852741，5分钟内有效。", "852741", 300),
            (
                "[UniSync] 인증번호는 963258 입니다. 3분 내에 입력하세요.",
                "963258",
                180,
            ),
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
            "Please verify your booking. Confirmation number: 839201",
            "Booking confirmation code: 839201",
            "To verify your identity call our helpdesk. Case 583920 is open.",
            "Your verification is complete. Customer number 77410922.",
            "Use code SAVE2025 at checkout for 20% off",
            "SUMMER50",
            "Your code is 482910 lines long",
            "Please confirm your delivery to 4500 Elm Street",
            "Verify the build 20261227 passed",
            "I'll verify ticket PRO-14612 tomorrow",
            "Error code is 10054",
            "Exit code: 137 oom; pid 48213",
            "const code: 100200;",
            "Pin code: 44600 Kathmandu",
            "Your code Rs 50000 deposited",
            "Reference 992817",
            "ID 55821903",
            "Your meeting code is 482910",
            "Your Wi-Fi password: 482910",
            "Your door PIN is 4281",
            "Code: 10020.99",
            "Verification code: 432 100 2910",
            "See @example.com #482910 in the developer docs",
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
    fn matches_context_and_keeps_complete_codes() {
        let config = OtpConfig::default();
        let samples = [
            ("482910 is your Facebook code", "482910", "482910"),
            ("Use 482910 as your verification code.", "482910", "482910"),
            (
                "Use 482910 as Microsoft account security code",
                "482910",
                "482910",
            ),
            ("Use code 482910 to sign in", "482910", "482910"),
            ("Enter code 482910 to verify your phone", "482910", "482910"),
            ("Access code: 482910", "482910", "482910"),
            ("Your Bank of America code is 482910", "482910", "482910"),
            ("enter this code:\n482910", "482910", "482910"),
            (
                "Your verification code is below\n\n482910",
                "482910",
                "482910",
            ),
            ("Steam Guard code: R7K2P", "R7K2P", "R7K2P"),
            ("Use the verification code below to sign in.\n\n482910", "482910", "482910"),
            ("Please use the following code to sign in:\n\n482910", "482910", "482910"),
            ("Code 482910", "482910", "482910"),
            ("PIN: 4821", "4821", "4821"),
            ("Your PIN is 4821", "4821", "4821"),
            ("Enter 482910 to log in", "482910", "482910"),
            ("482910 is your WhatsApp login key", "482910", "482910"),
            ("Your verification code is XKCDQZ", "XKCDQZ", "XKCDQZ"),
            ("验证码482910，请勿泄露", "482910", "482910"),
            ("【支付宝】校验码4829，用于登录", "4829", "4829"),
            ("İstanbul’dan selamlar — 验证码：482910", "482910", "482910"),
            ("İstanbul verification code：482910", "482910", "482910"),
            ("ẞ K — verification code: 482910", "482910", "482910"),
            (
                "Security code for your Chase call: 482910",
                "482910",
                "482910",
            ),
            (
                "Your verification code for your phone is 48291033",
                "48291033",
                "48291033",
            ),
            ("OTP: 482910/- valid 5 min", "482910", "482910"),
            ("Ваш код подтверждения: 482910", "482910", "482910"),
            ("رمز التحقق الخاص بك هو ٤٨٢٩١٠", "482910", "482910"),
            ("Il tuo codice di verifica è 482910", "482910", "482910"),
            ("Twój kod weryfikacyjny to: 482910", "482910", "482910"),
            ("Doğrulama kodunuz: 482910", "482910", "482910"),
            ("Mã xác minh của bạn là: 482910", "482910", "482910"),
            ("আপনার যাচাইকরণ কোড হলো ৪৮২৯১০", "482910", "482910"),
            ("आपका सत्यापन कोड ४८२९१० है।", "482910", "482910"),
            (
                "Your Google verification code is 482 910 33",
                "482 910 33",
                "48291033",
            ),
            (
                "Your verification code is ABCD-1234",
                "ABCD-1234",
                "ABCD-1234",
            ),
            (
                "Your verification code is WA-482-910",
                "WA-482-910",
                "482910",
            ),
        ];
        for (text, code, normalized) in samples {
            let result =
                extract_otp(&sms(text), &config).unwrap_or_else(|| panic!("missed {text:?}"));
            assert_eq!(result.code, code, "{text:?}");
            assert_eq!(result.normalized_code, normalized, "{text:?}");
        }
    }

    #[test]
    fn sender_labels_use_the_service_without_syncing_addresses_or_titles() {
        let mut message = sms("Verification code: 482910");
        message.sender = Some("Alice Sender <private@example.com>".into());
        message.title = Some("Private inbox title".into());
        let result = extract_otp(&message, &OtpConfig::default()).unwrap();
        assert_eq!(result.otp_info.sender_label.as_deref(), Some("example.com"));
        assert_eq!(result.otp_info.service_name.as_deref(), Some("Example"));

        message.sender = Some("Alice Sender".into());
        let result = extract_otp(&message, &OtpConfig::default()).unwrap();
        assert!(result.otp_info.sender_label.is_none());
        assert!(result.otp_info.service_name.is_none());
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
        suppressed.sender = Some("SpamBank".into());
        assert!(extract_otp(&suppressed, &cfg).is_none());
        suppressed.sender = Some("SpamBank Alerts".into());
        assert!(extract_otp(&suppressed, &cfg).is_some());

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
