//! UniSync Spaces (v5.1): Cryptographic Personal vs. Work isolation, controlled 1-item bridging,
//! and sub-0.5 ms 4-tier local context auto-routing (`CD-16`–`CD-19`).

use crate::crypto::{hkdf_sha256_32, xchacha_open, xchacha_seal, CryptoError};
use serde::{Deserialize, Serialize};
use std::fmt;
use unisync_protocol::{BridgedItemEnvelope, PasteRecord, SpaceId, SpaceRole};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// Exact HKDF-SHA256 info label for deriving `k_space_personal` from `circle_secret_epoch_key`.
pub const SPACE_PERSONAL_KDF_INFO: &[u8] = b"unisync-space-personal-v1";

/// Exact HKDF-SHA256 info label for deriving `k_space_work` from `circle_secret_epoch_key`.
pub const SPACE_WORK_KDF_INFO: &[u8] = b"unisync-space-work-v1";

/// Default ephemeral TTL for a controlled `Bridge Once` item (15 minutes, per `CD-19`).
pub const DEFAULT_BRIDGE_TTL_MS: u64 = 15 * 60 * 1000;

const SPACE_AEAD_DOMAIN: &[u8] = b"unisync-space-aead-v1";

/// Derives the domain-separated 256-bit HKDF-SHA256 Space sub-key for `space`
/// from the circle's `circle_secret_epoch_key`.
pub fn derive_space_key(
    circle_secret_epoch_key: &[u8; 32],
    space: SpaceId,
) -> Result<[u8; 32], CryptoError> {
    let info = match space {
        SpaceId::Personal => SPACE_PERSONAL_KDF_INFO,
        SpaceId::Work => SPACE_WORK_KDF_INFO,
    };
    hkdf_sha256_32(b"", circle_secret_epoch_key, info)
}

/// Pair of domain-separated Space sub-keys derived from one `circle_secret_epoch_key`.
/// Automatically zeroized on drop.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct SpaceKeys {
    personal: [u8; 32],
    work: [u8; 32],
}

impl fmt::Debug for SpaceKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpaceKeys")
            .field("personal", &"[REDACTED]")
            .field("work", &"[REDACTED]")
            .finish()
    }
}

impl SpaceKeys {
    /// Derives both `k_space_personal` and `k_space_work` via HKDF-SHA256.
    pub fn derive(circle_secret_epoch_key: &[u8; 32]) -> Result<Self, CryptoError> {
        Ok(Self {
            personal: derive_space_key(circle_secret_epoch_key, SpaceId::Personal)?,
            work: derive_space_key(circle_secret_epoch_key, SpaceId::Work)?,
        })
    }

    pub fn key_for(&self, space: SpaceId) -> &[u8; 32] {
        match space {
            SpaceId::Personal => &self.personal,
            SpaceId::Work => &self.work,
        }
    }

    pub fn personal(&self) -> &[u8; 32] {
        &self.personal
    }

    pub fn work(&self) -> &[u8; 32] {
        &self.work
    }

    /// Seals `plaintext` for `space` using XChaCha20-Poly1305 with `space_id` bound into AAD.
    pub fn seal(
        &self,
        space: SpaceId,
        extra_aad: &[u8],
        plaintext: &[u8],
    ) -> Result<([u8; 24], Vec<u8>), CryptoError> {
        let aad = build_space_aad(space, extra_aad);
        xchacha_seal(self.key_for(space), &aad, plaintext)
    }

    /// Opens an XChaCha20-Poly1305 ciphertext for `space`, authenticating `space_id` in AAD.
    pub fn open(
        &self,
        space: SpaceId,
        nonce: &[u8; 24],
        extra_aad: &[u8],
        ciphertext: &[u8],
    ) -> Result<Vec<u8>, CryptoError> {
        let aad = build_space_aad(space, extra_aad);
        xchacha_open(self.key_for(space), nonce, &aad, ciphertext)
    }
}

fn build_space_aad(space: SpaceId, extra_aad: &[u8]) -> Vec<u8> {
    let mut aad = Vec::with_capacity(SPACE_AEAD_DOMAIN.len() + 1 + extra_aad.len());
    aad.extend_from_slice(SPACE_AEAD_DOMAIN);
    aad.push(space.as_u8());
    aad.extend_from_slice(extra_aad);
    aad
}

/// Encrypts `plaintext` under the HKDF-derived sub-key for `space` with `space_id` bound into AAD.
/// Ciphertext sealed for `SpaceId::Personal` cannot be decrypted under `SpaceId::Work` and vice versa.
pub fn seal_for_space(
    circle_secret_epoch_key: &[u8; 32],
    space: SpaceId,
    extra_aad: &[u8],
    plaintext: &[u8],
) -> Result<([u8; 24], Vec<u8>), CryptoError> {
    let key = Zeroizing::new(derive_space_key(circle_secret_epoch_key, space)?);
    let aad = build_space_aad(space, extra_aad);
    xchacha_seal(&key, &aad, plaintext)
}

/// Decrypts an XChaCha20-Poly1305 ciphertext produced by [`seal_for_space`].
pub fn open_for_space(
    circle_secret_epoch_key: &[u8; 32],
    space: SpaceId,
    nonce: &[u8; 24],
    extra_aad: &[u8],
    ciphertext: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    let key = Zeroizing::new(derive_space_key(circle_secret_epoch_key, space)?);
    let aad = build_space_aad(space, extra_aad);
    xchacha_open(&key, nonce, &aad, ciphertext)
}

/// Returns `true` iff a peer advertising `peer_allowed_spaces` bitmask is authorized to receive
/// normal sync traffic for `space`.
#[inline]
pub fn can_sync_space_to_peer(space: SpaceId, peer_allowed_spaces: u8) -> bool {
    (peer_allowed_spaces & space.bit_mask()) != 0
}

/// Returns `true` iff a record belonging to `space` may be transmitted to a peer advertising
/// `peer_allowed_spaces`, either because the peer is natively permitted in `space` OR because an
/// explicit, unexpired `bridged_grant` authorizes delivery into a Space the peer permits.
pub fn should_sync_record_to_peer(
    space: SpaceId,
    peer_allowed_spaces: u8,
    bridged_grant: Option<&BridgedItemEnvelope>,
    now_ms: u64,
) -> bool {
    if can_sync_space_to_peer(space, peer_allowed_spaces) {
        return true;
    }
    if let Some(grant) = bridged_grant {
        let not_expired = grant.expires_at_ms.is_none_or(|exp| exp > now_ms);
        return not_expired
            && grant.source_space == space
            && can_sync_space_to_peer(grant.target_space, peer_allowed_spaces);
    }
    false
}

/// Wraps `record` in an explicit single-item cross-space bridge envelope (`CD-19`).
///
/// If `ttl_ms` is `Some(ttl)`, the envelope expires at `now_ms + ttl` (clamped to any earlier
/// `record.expires_at_ms` so bridging never extends an ephemeral OTP's lifetime).
/// Pass `Some(DEFAULT_BRIDGE_TTL_MS)` for the standard 15-minute ephemeral auto-burn.
pub fn create_bridged_envelope(
    record: PasteRecord,
    source_space: SpaceId,
    target_space: SpaceId,
    ttl_ms: Option<u64>,
    now_ms: u64,
) -> BridgedItemEnvelope {
    let bridge_exp = ttl_ms.map(|ttl| now_ms.saturating_add(ttl));
    let expires_at_ms = match (record.expires_at_ms, bridge_exp) {
        (Some(rec_exp), Some(br_exp)) => Some(rec_exp.min(br_exp)),
        (a, b) => a.or(b),
    };
    BridgedItemEnvelope {
        record,
        source_space,
        target_space,
        expires_at_ms,
        bridged_at_ms: now_ms,
    }
}

// ── 4-Tier Local <0.5ms Space Auto-Router (CD-17) ───────────────────────────────────────────────

/// Signal category matched by a user-defined [`SpaceRoutingRule`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpaceRuleMatchKind {
    AppId,
    Domain,
    BrowserProfile,
    WifiSsid,
    OsFocus,
    Schedule,
}

impl SpaceRuleMatchKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AppId => "app_id",
            Self::Domain => "domain",
            Self::BrowserProfile => "browser_profile",
            Self::WifiSsid => "wifi_ssid",
            Self::OsFocus => "os_focus",
            Self::Schedule => "schedule",
        }
    }

    pub fn from_str_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "app_id" | "appid" | "app" => Some(Self::AppId),
            "domain" | "host" => Some(Self::Domain),
            "browser_profile" | "browserprofile" | "profile" => Some(Self::BrowserProfile),
            "wifi_ssid" | "wifissid" | "wifi" | "ssid" => Some(Self::WifiSsid),
            "os_focus" | "osfocus" | "focus" => Some(Self::OsFocus),
            "schedule" | "hours" | "work_hours" => Some(Self::Schedule),
            _ => None,
        }
    }
}

/// Local or CRDT-synced context rule evaluated in ascending `priority` order
/// (lower numeric `priority` = higher precedence; tie-broken by `rule_id ASC`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceRoutingRule {
    pub rule_id: String,
    pub match_kind: SpaceRuleMatchKind,
    pub pattern: String,
    pub target_space: SpaceId,
    pub priority: i32,
    pub enabled: bool,
}

/// Which precedence tier of the `CD-17` 4-tier auto-router produced a routing decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutingTier {
    /// Tier 1: Active Space Focus Lock / Work-Safe lock overrides everything.
    FocusLock,
    /// Tier 2: Dedicated device role (`PersonalOnly` / `WorkOnly`).
    DeviceRole,
    /// Tier 3a: Priority-ordered user rule match.
    RuleMatch,
    /// Tier 3b: Built-in Work / Personal app, browser profile, OS focus, or domain heuristic.
    DefaultHeuristic,
    /// Tier 4: Fallback space when no higher tier matched.
    Fallback,
}

/// Snapshot of local OS foreground/environment signals at clipboard capture time.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureContext {
    /// Tier 1: When `Some(space)` (e.g. `Work Safe` lock -> `Some(SpaceId::Work)`), forces that Space.
    pub focus_lock: Option<SpaceId>,
    /// Tier 2: Device's configured Space role (`PersonalOnly`, `WorkOnly`, or `Dual`).
    pub device_role: SpaceRole,
    /// Foreground application bundle ID / executable name (e.g. `"com.microsoft.VSCode"`, `"Code.exe"`).
    pub source_app_id: Option<String>,
    /// Human-readable foreground application name (e.g. `"VS Code"`, `"Slack"`, `"WhatsApp"`).
    pub source_app_name: Option<String>,
    /// Active browser profile label if detected (e.g. `"Work"`, `"Personal"`).
    pub browser_profile: Option<String>,
    /// Active browser tab host or extracted URL domain (e.g. `"linear.app"`, `"mail.company.com"`).
    pub active_domain: Option<String>,
    /// Connected Wi-Fi SSID if available (e.g. `"CorpWiFi-5G"`).
    pub wifi_ssid: Option<String>,
    /// Active OS Focus / Do Not Disturb mode name (e.g. `"Work"`, `"Personal"`).
    pub os_focus_mode: Option<String>,
    /// Local day of week (`0 = Monday ..= 6 = Sunday`) for `Schedule` rules.
    pub local_weekday: Option<u8>,
    /// Local minutes since midnight (`0..1440`) for `Schedule` rules.
    pub local_minute_of_day: Option<u16>,
    /// Tier 4 fallback Space when no lock, dedicated role, rule, or heuristic matches.
    pub fallback_space: SpaceId,
}

/// Deterministic output of [`resolve_capture_space`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceRoutingDecision {
    pub space: SpaceId,
    pub tier: RoutingTier,
    pub matched_rule_id: Option<String>,
    pub reason: String,
}

/// Resolves which Space a freshly captured clipboard item belongs to in `<0.5 ms` locally,
/// strictly obeying the 4-tier `CD-17` precedence ladder:
///
/// 1. **Tier 1 (`FocusLock`):** Active Space Focus Lock / Work-Safe mode.
/// 2. **Tier 2 (`DeviceRole`):** Dedicated `PersonalOnly` or `WorkOnly` hardware role.
/// 3. **Tier 3a (`RuleMatch`):** Priority-ordered (`priority ASC`, then `rule_id ASC`) enabled user rules.
/// 4. **Tier 3b (`DefaultHeuristic`):** Built-in OS Focus, Browser Profile, Work/Personal app & domain heuristics.
/// 5. **Tier 4 (`Fallback`):** `ctx.fallback_space` (defaults to `SpaceId::Personal`).
pub fn resolve_capture_space(
    ctx: &CaptureContext,
    rules: &[SpaceRoutingRule],
) -> SpaceRoutingDecision {
    // Tier 1: Active Focus / Work-Safe Lock
    if let Some(locked) = ctx.focus_lock {
        return SpaceRoutingDecision {
            space: locked,
            tier: RoutingTier::FocusLock,
            matched_rule_id: None,
            reason: format!("focus_lock:{}", locked.as_str()),
        };
    }

    // Tier 2: Dedicated Device Space Role
    match ctx.device_role {
        SpaceRole::PersonalOnly => {
            return SpaceRoutingDecision {
                space: SpaceId::Personal,
                tier: RoutingTier::DeviceRole,
                matched_rule_id: None,
                reason: "device_role:personal_only".into(),
            };
        }
        SpaceRole::WorkOnly => {
            return SpaceRoutingDecision {
                space: SpaceId::Work,
                tier: RoutingTier::DeviceRole,
                matched_rule_id: None,
                reason: "device_role:work_only".into(),
            };
        }
        SpaceRole::Dual => {}
    }

    // Tier 3a: Priority-ordered enabled user rules (single-pass min lookup — zero allocation)
    let mut best_rule: Option<&SpaceRoutingRule> = None;
    for rule in rules {
        if !rule.enabled {
            continue;
        }
        if let Some(cur) = best_rule {
            let ordering = (rule.priority, rule.rule_id.as_str())
                .cmp(&(cur.priority, cur.rule_id.as_str()));
            if ordering != std::cmp::Ordering::Less {
                continue;
            }
        }
        if rule_matches(rule, ctx) {
            best_rule = Some(rule);
        }
    }
    if let Some(rule) = best_rule {
        return SpaceRoutingDecision {
            space: rule.target_space,
            tier: RoutingTier::RuleMatch,
            matched_rule_id: Some(rule.rule_id.clone()),
            reason: format!("rule:{}:{}", rule.match_kind.as_str(), rule.pattern),
        };
    }

    // Tier 3b: Built-in Work / Personal heuristics
    if let Some((space, reason)) = match_builtin_heuristic(ctx) {
        return SpaceRoutingDecision {
            space,
            tier: RoutingTier::DefaultHeuristic,
            matched_rule_id: None,
            reason: reason.to_string(),
        };
    }

    // Tier 4: Fallback
    SpaceRoutingDecision {
        space: ctx.fallback_space,
        tier: RoutingTier::Fallback,
        matched_rule_id: None,
        reason: format!("fallback:{}", ctx.fallback_space.as_str()),
    }
}

fn rule_matches(rule: &SpaceRoutingRule, ctx: &CaptureContext) -> bool {
    let pat = rule.pattern.trim();
    if pat.is_empty() {
        return false;
    }
    match rule.match_kind {
        SpaceRuleMatchKind::AppId => {
            ctx.source_app_id
                .as_deref()
                .is_some_and(|v| wildcard_or_eq_ci(pat, v.trim()))
                || ctx
                    .source_app_name
                    .as_deref()
                    .is_some_and(|v| wildcard_or_eq_ci(pat, v.trim()))
        }
        SpaceRuleMatchKind::Domain => ctx
            .active_domain
            .as_deref()
            .is_some_and(|dom| domain_matches(pat, dom)),
        SpaceRuleMatchKind::BrowserProfile => ctx
            .browser_profile
            .as_deref()
            .is_some_and(|v| wildcard_or_eq_ci(pat, v.trim())),
        SpaceRuleMatchKind::WifiSsid => ctx
            .wifi_ssid
            .as_deref()
            .is_some_and(|v| wildcard_or_eq_ci(pat, v.trim())),
        SpaceRuleMatchKind::OsFocus => ctx
            .os_focus_mode
            .as_deref()
            .is_some_and(|v| wildcard_or_eq_ci(pat, v.trim())),
        SpaceRuleMatchKind::Schedule => schedule_matches(pat, ctx.local_weekday, ctx.local_minute_of_day),
    }
}

/// ASCII case-insensitive exact match, or linear-time wildcard glob (`*`) when `pattern` contains `*`.
fn wildcard_or_eq_ci(pattern: &str, text: &str) -> bool {
    if !pattern.as_bytes().contains(&b'*') {
        return pattern.eq_ignore_ascii_case(text);
    }
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < t.len() {
        if pi < p.len() && p[pi].eq_ignore_ascii_case(&t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

fn normalize_domain_host(raw: &str) -> &str {
    let mut s = raw.trim();
    if let Some(rest) = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
    {
        s = rest;
    }
    if let Some(idx) = s.find(['/', '?', '#']) {
        s = &s[..idx];
    }
    if let Some(at) = s.rfind('@') {
        s = &s[at + 1..];
    }
    if let Some(colon) = s.rfind(':') {
        if s[colon + 1..].bytes().all(|b| b.is_ascii_digit()) {
            s = &s[..colon];
        }
    }
    s = s.trim_end_matches('.');
    if s.len() > 4 && s.get(..4).is_some_and(|prefix| prefix.eq_ignore_ascii_case("www.")) {
        s = &s[4..];
    }
    s
}

fn domain_matches(pattern: &str, domain: &str) -> bool {
    let host = normalize_domain_host(domain);
    if host.is_empty() {
        return false;
    }
    let trimmed = pattern.trim();
    if trimmed.contains('*') && !trimmed.starts_with("*.") {
        return wildcard_or_eq_ci(trimmed, host);
    }
    let clean_pat = trimmed
        .strip_prefix("*.")
        .or_else(|| trimmed.strip_prefix('@'))
        .unwrap_or(trimmed);
    let clean_pat = normalize_domain_host(clean_pat);
    if clean_pat.is_empty() {
        return false;
    }
    if host.eq_ignore_ascii_case(clean_pat) {
        return true;
    }
    // Strict subdomain boundary match: "mail.company.com" matches "company.com",
    // whereas "evilcompany.com" does NOT.
    if host.len() > clean_pat.len() {
        let prefix_len = host.len() - clean_pat.len();
        return host.as_bytes()[prefix_len - 1] == b'.'
            && host[prefix_len..].eq_ignore_ascii_case(clean_pat);
    }
    false
}

/// Evaluates lightweight schedule specs such as `"mon-fri 09:00-17:30"`, `"09:00-18:00"`,
/// `"mon,wed,fri 08:30-17:00"`, or overnight `"22:00-06:00"`.
fn schedule_matches(pattern: &str, weekday: Option<u8>, minute_of_day: Option<u16>) -> bool {
    let Some(minute) = minute_of_day else {
        return false;
    };
    if minute >= 1440 {
        return false;
    }
    let parts: Vec<&str> = pattern.split_whitespace().collect();
    let (days_spec, time_spec) = match parts.as_slice() {
        [time] => (None, *time),
        [days, time] => (Some(*days), *time),
        _ => return false,
    };

    if let Some(days) = days_spec {
        let Some(wd) = weekday else {
            return false;
        };
        if wd > 6 || !weekday_in_spec(wd, days) {
            return false;
        }
    }

    let Some((start_str, end_str)) = time_spec.split_once('-') else {
        return false;
    };
    let (Some(start_min), Some(end_min)) = (parse_hhmm(start_str), parse_hhmm(end_str)) else {
        return false;
    };

    if start_min <= end_min {
        minute >= start_min && minute < end_min
    } else {
        // Overnight range (e.g. 22:00-06:00)
        minute >= start_min || minute < end_min
    }
}

fn parse_weekday_token(tok: &str) -> Option<u8> {
    match tok.trim().to_ascii_lowercase().as_str() {
        "mon" | "monday" | "0" => Some(0),
        "tue" | "tues" | "tuesday" | "1" => Some(1),
        "wed" | "wednesday" | "2" => Some(2),
        "thu" | "thur" | "thurs" | "thursday" | "3" => Some(3),
        "fri" | "friday" | "4" => Some(4),
        "sat" | "saturday" | "5" => Some(5),
        "sun" | "sunday" | "6" => Some(6),
        _ => None,
    }
}

fn weekday_in_spec(wd: u8, spec: &str) -> bool {
    if spec.eq_ignore_ascii_case("weekdays") {
        return wd <= 4;
    }
    if spec.eq_ignore_ascii_case("weekends") || spec.eq_ignore_ascii_case("weekend") {
        return wd >= 5;
    }
    if spec.eq_ignore_ascii_case("daily") || spec == "*" {
        return true;
    }
    for segment in spec.split(',') {
        let seg = segment.trim();
        if let Some((a, b)) = seg.split_once('-') {
            if let (Some(start), Some(end)) = (parse_weekday_token(a), parse_weekday_token(b)) {
                let matched = if start <= end {
                    wd >= start && wd <= end
                } else {
                    wd >= start || wd <= end
                };
                if matched {
                    return true;
                }
            }
        } else if parse_weekday_token(seg) == Some(wd) {
            return true;
        }
    }
    false
}

fn parse_hhmm(raw: &str) -> Option<u16> {
    let (h, m) = raw.trim().split_once(':')?;
    let hours: u16 = h.parse().ok()?;
    let mins: u16 = m.parse().ok()?;
    if (hours == 24 && mins == 0) || (hours < 24 && mins < 60) {
        Some(hours * 60 + mins)
    } else {
        None
    }
}

const BUILTIN_WORK_APP_TOKENS: &[&str] = &[
    "com.microsoft.vscode",
    "visual studio code",
    "vs code",
    "code.exe",
    "cursor",
    "windsurf",
    "zed",
    "jetbrains",
    "intellij",
    "rustrover",
    "webstorm",
    "pycharm",
    "goland",
    "clion",
    "com.apple.dt.xcode",
    "xcode",
    "com.tinyspeck.slackmacgap",
    "slack",
    "com.linear",
    "linear",
    "com.figma.desktop",
    "figma",
    "com.microsoft.teams",
    "microsoft teams",
    "com.microsoft.outlook",
    "outlook",
    "notion",
    "jira",
    "confluence",
    "us.zoom.xos",
    "zoom",
    "postman",
    "insomnia",
    "docker",
    "iterm",
    "warp",
    "ghostty",
    "wezterm",
    "alacritty",
    "windowsterminal",
];

const BUILTIN_PERSONAL_APP_TOKENS: &[&str] = &[
    "net.whatsapp.whatsapp",
    "whatsapp",
    "com.apple.mobilesms",
    "messages",
    "imessage",
    "org.telegram.desktop",
    "telegram",
    "org.whispersystems.signal-desktop",
    "signal",
    "com.hnc.discord",
    "discord",
    "com.apple.photos",
    "photos",
    "com.spotify.client",
    "spotify",
    "com.apple.music",
    "steam",
    "netflix",
    "facetime",
    "instagram",
    "tiktok",
];

const BUILTIN_WORK_DOMAINS: &[&str] = &[
    "linear.app",
    "figma.com",
    "slack.com",
    "github.com",
    "gitlab.com",
    "atlassian.net",
    "jira.com",
    "notion.so",
    "console.aws.amazon.com",
    "portal.azure.com",
    "console.cloud.google.com",
    "vercel.com",
    "datadoghq.com",
    "sentry.io",
    "pagerduty.com",
    "okta.com",
];

const BUILTIN_PERSONAL_DOMAINS: &[&str] = &[
    "web.whatsapp.com",
    "instagram.com",
    "netflix.com",
    "spotify.com",
    "reddit.com",
    "youtube.com",
    "tiktok.com",
    "x.com",
    "twitter.com",
    "facebook.com",
    "messenger.com",
    "amazon.com",
    "icloud.com",
];

fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
}

fn match_app_tokens(app_id: Option<&str>, app_name: Option<&str>, tokens: &[&str]) -> bool {
    for candidate in [app_id, app_name].into_iter().flatten() {
        let trimmed = candidate.trim();
        if trimmed.is_empty() {
            continue;
        }
        for token in tokens {
            if trimmed.eq_ignore_ascii_case(token) || contains_ascii_ci(trimmed, token) {
                return true;
            }
        }
    }
    false
}

fn match_builtin_heuristic(ctx: &CaptureContext) -> Option<(SpaceId, &'static str)> {
    // 1. OS Focus mode heuristic
    if let Some(focus) = ctx.os_focus_mode.as_deref() {
        if contains_ascii_ci(focus, "work") {
            return Some((SpaceId::Work, "heuristic:os_focus:work"));
        }
        if contains_ascii_ci(focus, "personal") || contains_ascii_ci(focus, "home") {
            return Some((SpaceId::Personal, "heuristic:os_focus:personal"));
        }
    }

    // 2. Browser profile heuristic
    if let Some(profile) = ctx.browser_profile.as_deref() {
        if contains_ascii_ci(profile, "work")
            || contains_ascii_ci(profile, "corp")
            || contains_ascii_ci(profile, "enterprise")
        {
            return Some((SpaceId::Work, "heuristic:browser_profile:work"));
        }
        if contains_ascii_ci(profile, "personal") || contains_ascii_ci(profile, "home") {
            return Some((SpaceId::Personal, "heuristic:browser_profile:personal"));
        }
    }

    // 3. Domain heuristic (checked before app heuristic so a browser tab on linear.app or whatsapp.com routes cleanly)
    if let Some(domain) = ctx.active_domain.as_deref() {
        if BUILTIN_WORK_DOMAINS
            .iter()
            .any(|d| domain_matches(d, domain))
        {
            return Some((SpaceId::Work, "heuristic:domain:work"));
        }
        if BUILTIN_PERSONAL_DOMAINS
            .iter()
            .any(|d| domain_matches(d, domain))
        {
            return Some((SpaceId::Personal, "heuristic:domain:personal"));
        }
    }

    // 4. Foreground App heuristic
    if match_app_tokens(
        ctx.source_app_id.as_deref(),
        ctx.source_app_name.as_deref(),
        BUILTIN_WORK_APP_TOKENS,
    ) {
        return Some((SpaceId::Work, "heuristic:app:work"));
    }
    if match_app_tokens(
        ctx.source_app_id.as_deref(),
        ctx.source_app_name.as_deref(),
        BUILTIN_PERSONAL_APP_TOKENS,
    ) {
        return Some((SpaceId::Personal, "heuristic:app:personal"));
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use unisync_protocol::{
        DeviceId, HlcTimestamp, PasteRepresentation, PasteType, SPACE_MASK_DUAL,
        SPACE_MASK_PERSONAL, SPACE_MASK_WORK,
    };
    use uuid::Uuid;

    fn sample_record(expires_at_ms: Option<u64>) -> PasteRecord {
        let dev = DeviceId([0x11; 16]);
        let hlc = HlcTimestamp::new(10_000, 1, dev);
        let bytes = b"hello space".to_vec();
        PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: dev,
            created_hlc: hlc,
            updated_hlc: hlc,
            copied_hlc: None,
            primary_type: PasteType::Text,
            content_hash: *blake3::hash(&bytes).as_bytes(),
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Text,
                mime_type: "text/plain".into(),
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
            expires_at_ms,
            relay_seen: vec![dev],
            otp_info: None,
        }
    }

    #[test]
    fn hkdf_space_keys_are_distinct_deterministic_and_isolate_aead() {
        let epoch_key = [0x42u8; 32];
        let keys = SpaceKeys::derive(&epoch_key).unwrap();
        assert_eq!(
            keys.personal(),
            &derive_space_key(&epoch_key, SpaceId::Personal).unwrap()
        );
        assert_eq!(
            keys.work(),
            &derive_space_key(&epoch_key, SpaceId::Work).unwrap()
        );
        assert_ne!(keys.personal(), keys.work());
        assert_ne!(keys.personal(), &epoch_key);
        assert_ne!(keys.work(), &epoch_key);
        assert!(format!("{keys:?}").contains("REDACTED"));

        let plaintext = b"top secret corporate roadmap";
        let (nonce, ct) = seal_for_space(&epoch_key, SpaceId::Work, b"item-1", plaintext).unwrap();
        let opened = open_for_space(&epoch_key, SpaceId::Work, &nonce, b"item-1", &ct).unwrap();
        assert_eq!(opened, plaintext);

        // Cross-space decryption MUST fail
        assert!(open_for_space(&epoch_key, SpaceId::Personal, &nonce, b"item-1", &ct).is_err());
        // Tampered extra AAD MUST fail
        assert!(open_for_space(&epoch_key, SpaceId::Work, &nonce, b"item-2", &ct).is_err());
        // Wrong epoch key MUST fail
        assert!(open_for_space(&[0x99u8; 32], SpaceId::Work, &nonce, b"item-1", &ct).is_err());

        // Reverse direction: Personal ciphertext rejected under Work key
        let (p_nonce, p_ct) = keys.seal(SpaceId::Personal, b"p1", b"personal note").unwrap();
        assert_eq!(
            keys.open(SpaceId::Personal, &p_nonce, b"p1", &p_ct).unwrap(),
            b"personal note"
        );
        assert!(keys.open(SpaceId::Work, &p_nonce, b"p1", &p_ct).is_err());
    }

    #[test]
    fn sync_filtering_and_bridged_envelope_enforces_allowed_spaces_and_ttl() {
        assert!(can_sync_space_to_peer(SpaceId::Personal, SPACE_MASK_PERSONAL));
        assert!(!can_sync_space_to_peer(SpaceId::Work, SPACE_MASK_PERSONAL));
        assert!(can_sync_space_to_peer(SpaceId::Work, SPACE_MASK_WORK));
        assert!(!can_sync_space_to_peer(SpaceId::Personal, SPACE_MASK_WORK));
        assert!(can_sync_space_to_peer(SpaceId::Personal, SPACE_MASK_DUAL));
        assert!(can_sync_space_to_peer(SpaceId::Work, SPACE_MASK_DUAL));

        let now = 1_000_000;
        let rec = sample_record(None);
        let bridge = create_bridged_envelope(
            rec,
            SpaceId::Personal,
            SpaceId::Work,
            Some(DEFAULT_BRIDGE_TTL_MS),
            now,
        );
        assert_eq!(bridge.expires_at_ms, Some(now + DEFAULT_BRIDGE_TTL_MS));
        assert_eq!(bridge.bridged_at_ms, now);

        // Work-only peer normally rejects Personal items, but accepts unexpired bridge into Work
        assert!(!should_sync_record_to_peer(
            SpaceId::Personal,
            SPACE_MASK_WORK,
            None,
            now
        ));
        assert!(should_sync_record_to_peer(
            SpaceId::Personal,
            SPACE_MASK_WORK,
            Some(&bridge),
            now + 60_000
        ));
        // Expired bridge is rejected
        assert!(!should_sync_record_to_peer(
            SpaceId::Personal,
            SPACE_MASK_WORK,
            Some(&bridge),
            now + DEFAULT_BRIDGE_TTL_MS
        ));

        // Bridging an OTP never extends its shorter expiry
        let otp_rec = sample_record(Some(now + 120_000));
        let otp_bridge = create_bridged_envelope(
            otp_rec,
            SpaceId::Personal,
            SpaceId::Work,
            Some(DEFAULT_BRIDGE_TTL_MS),
            now,
        );
        assert_eq!(otp_bridge.expires_at_ms, Some(now + 120_000));
    }

    #[test]
    fn four_tier_auto_router_obeys_precedence_and_sub_half_ms_latency() {
        let rules = vec![
            SpaceRoutingRule {
                rule_id: "r-low-prio".into(),
                match_kind: SpaceRuleMatchKind::WifiSsid,
                pattern: "CorpWiFi*".into(),
                target_space: SpaceId::Work,
                priority: 50,
                enabled: true,
            },
            SpaceRoutingRule {
                rule_id: "r-high-prio".into(),
                match_kind: SpaceRuleMatchKind::AppId,
                pattern: "com.custom.personal".into(),
                target_space: SpaceId::Personal,
                priority: 10,
                enabled: true,
            },
            SpaceRoutingRule {
                rule_id: "r-disabled".into(),
                match_kind: SpaceRuleMatchKind::AppId,
                pattern: "*".into(),
                target_space: SpaceId::Work,
                priority: 1,
                enabled: false,
            },
            SpaceRoutingRule {
                rule_id: "r-domain".into(),
                match_kind: SpaceRuleMatchKind::Domain,
                pattern: "company.com".into(),
                target_space: SpaceId::Work,
                priority: 20,
                enabled: true,
            },
            SpaceRoutingRule {
                rule_id: "r-schedule".into(),
                match_kind: SpaceRuleMatchKind::Schedule,
                pattern: "mon-fri 09:00-17:30".into(),
                target_space: SpaceId::Work,
                priority: 80,
                enabled: true,
            },
        ];

        // Tier 1: FocusLock beats dedicated PersonalOnly device & rules
        let d1 = resolve_capture_space(
            &CaptureContext {
                focus_lock: Some(SpaceId::Work),
                device_role: SpaceRole::PersonalOnly,
                source_app_id: Some("com.custom.personal".into()),
                ..Default::default()
            },
            &rules,
        );
        assert_eq!(d1.space, SpaceId::Work);
        assert_eq!(d1.tier, RoutingTier::FocusLock);

        // Tier 2: DeviceRole beats user rules & heuristics
        let d2 = resolve_capture_space(
            &CaptureContext {
                device_role: SpaceRole::PersonalOnly,
                source_app_name: Some("VS Code".into()),
                wifi_ssid: Some("CorpWiFi-5G".into()),
                ..Default::default()
            },
            &rules,
        );
        assert_eq!(d2.space, SpaceId::Personal);
        assert_eq!(d2.tier, RoutingTier::DeviceRole);

        // Tier 3a: Priority-ordered rules (priority 10 beats priority 50; disabled priority 1 ignored)
        let d3 = resolve_capture_space(
            &CaptureContext {
                device_role: SpaceRole::Dual,
                source_app_id: Some("com.custom.personal".into()),
                wifi_ssid: Some("CorpWiFi-5G".into()),
                ..Default::default()
            },
            &rules,
        );
        assert_eq!(d3.space, SpaceId::Personal);
        assert_eq!(d3.tier, RoutingTier::RuleMatch);
        assert_eq!(d3.matched_rule_id.as_deref(), Some("r-high-prio"));

        // Subdomain match vs non-boundary suffix
        let d_dom = resolve_capture_space(
            &CaptureContext {
                device_role: SpaceRole::Dual,
                active_domain: Some("https://mail.company.com/inbox".into()),
                ..Default::default()
            },
            &rules,
        );
        assert_eq!(d_dom.space, SpaceId::Work);
        assert_eq!(d_dom.matched_rule_id.as_deref(), Some("r-domain"));

        let d_evil = resolve_capture_space(
            &CaptureContext {
                device_role: SpaceRole::Dual,
                active_domain: Some("evilcompany.com".into()),
                ..Default::default()
            },
            &rules,
        );
        assert_eq!(d_evil.tier, RoutingTier::Fallback);
        assert_eq!(d_evil.space, SpaceId::Personal);

        // Schedule rule match on Wednesday 10:15
        let d_sched = resolve_capture_space(
            &CaptureContext {
                device_role: SpaceRole::Dual,
                local_weekday: Some(2),
                local_minute_of_day: Some(10 * 60 + 15),
                ..Default::default()
            },
            &rules,
        );
        assert_eq!(d_sched.space, SpaceId::Work);
        assert_eq!(d_sched.matched_rule_id.as_deref(), Some("r-schedule"));

        // Tier 3b: Built-in Work & Personal heuristics
        let d_vscode = resolve_capture_space(
            &CaptureContext {
                device_role: SpaceRole::Dual,
                source_app_name: Some("VS Code".into()),
                ..Default::default()
            },
            &[],
        );
        assert_eq!(d_vscode.space, SpaceId::Work);
        assert_eq!(d_vscode.tier, RoutingTier::DefaultHeuristic);

        let d_wa = resolve_capture_space(
            &CaptureContext {
                device_role: SpaceRole::Dual,
                source_app_name: Some("WhatsApp".into()),
                ..Default::default()
            },
            &[],
        );
        assert_eq!(d_wa.space, SpaceId::Personal);
        assert_eq!(d_wa.tier, RoutingTier::DefaultHeuristic);

        // Latency sanity check: 1000 evaluations must stay well under 500us/call
        let ctx = CaptureContext {
            device_role: SpaceRole::Dual,
            source_app_name: Some("Slack".into()),
            active_domain: Some("docs.linear.app".into()),
            wifi_ssid: Some("HomeWiFi".into()),
            local_weekday: Some(6),
            local_minute_of_day: Some(14 * 60),
            ..Default::default()
        };
        let start = Instant::now();
        for _ in 0..1_000 {
            let dec = resolve_capture_space(&ctx, &rules);
            assert_eq!(dec.space, SpaceId::Work);
        }
        let elapsed_per_call_us = start.elapsed().as_micros() as f64 / 1_000.0;
        assert!(
            elapsed_per_call_us < 500.0,
            "space router exceeded 0.5ms budget: {elapsed_per_call_us:.2}us"
        );
    }
}
