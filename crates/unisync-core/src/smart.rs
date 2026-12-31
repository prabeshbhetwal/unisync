//! Intent-Driven Smart Views (Smart Lenses) & Local Data Detectors.
//!
//! All classification and entity extraction runs 100% locally with zero network requests,
//! layering intent-driven views over UniSync's lossless 7-representation `PasteRecord` model.

use crate::clock::now_unix_ms;
use crate::policy::parse_color;
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;
use regex::Regex;
use std::collections::HashSet;
use std::sync::OnceLock;
use unisync_protocol::{
    ColorInfo, DetectedEntity, DetectedEntityKind, PasteRecord, PasteType, SmartLens,
};

/// Maximum text prefix scanned by local entity detectors (64 KiB) to guarantee sub-millisecond UI rendering.
const MAX_DETECT_BYTES: usize = 64 * 1024;
/// Maximum number of detected entities returned for a single record.
const MAX_ENTITIES_PER_RECORD: usize = 16;

/// Classifies a `PasteRecord` into its primary UniSync Smart Lens.
pub fn classify_smart_lens(record: &PasteRecord) -> SmartLens {
    if record.otp_info.is_some() {
        return SmartLens::Codes;
    }
    match record.primary_type {
        PasteType::Image => return SmartLens::Media,
        PasteType::File => return SmartLens::Files,
        PasteType::Color => return SmartLens::DevDesign,
        _ => {}
    }

    if record.is_code_snippet {
        return SmartLens::DevDesign;
    }

    let entities = detect_entities(record);
    if entities.iter().any(|e| {
        matches!(
            e.kind,
            DetectedEntityKind::Json | DetectedEntityKind::Jwt | DetectedEntityKind::Uuid
        )
    }) {
        return SmartLens::DevDesign;
    }

    if record.primary_type == PasteType::Url
        || entities.iter().any(|e| {
            matches!(
                e.kind,
                DetectedEntityKind::Email
                    | DetectedEntityKind::Phone
                    | DetectedEntityKind::TrackingNumber
            )
        })
    {
        return SmartLens::WebContacts;
    }

    SmartLens::Notes
}

/// Runs all local, zero-network Data Detectors against a `PasteRecord`.
pub fn detect_entities(record: &PasteRecord) -> Vec<DetectedEntity> {
    let mut entities: Vec<DetectedEntity> = Vec::new();
    let mut seen: HashSet<(DetectedEntityKind, String)> = HashSet::new();

    let mut push = |entity: DetectedEntity| {
        if entities.len() >= MAX_ENTITIES_PER_RECORD {
            return;
        }
        if seen.insert((entity.kind, entity.value.clone())) {
            entities.push(entity);
        }
    };

    // 1. OTP entity
    if let Some(ref otp) = record.otp_info {
        let label = match otp.service_name.as_deref() {
            Some(svc) => format!("{svc} code"),
            None => "Verification code".to_string(),
        };
        let action_url = otp
            .domain_hint
            .as_deref()
            .filter(|d| !d.is_empty() && !d.contains(char::is_whitespace))
            .map(|d| format!("https://{d}"));
        let meta = serde_json::json!({
            "channel": otp.channel,
            "service_name": otp.service_name,
            "domain_hint": otp.domain_hint,
            "confidence": otp.confidence,
            "consumed_at_ms": otp.consumed_at_ms,
            "expires_at_ms": record.expires_at_ms,
        })
        .to_string();
        push(DetectedEntity {
            kind: DetectedEntityKind::Otp,
            value: otp.normalized_code.clone(),
            label,
            action_url,
            metadata: Some(meta),
        });
    }

    // 2. Color entity (from record.color_info or trimmed plain text)
    let raw_text_owned = extract_inspectable_text(record);
    let text = raw_text_owned.as_deref().unwrap_or("");
    let trimmed = text.trim();

    if let Some(color) = record
        .color_info
        .clone()
        .or_else(|| (!trimmed.is_empty() && trimmed.len() <= 48).then(|| parse_color(trimmed)).flatten())
    {
        push(build_color_entity(&color));
    }

    if trimmed.is_empty() || record.otp_info.is_some() {
        return entities;
    }

    // 3. JWT (safely base64url-decoded locally; never verifies secret)
    for jwt in detect_jwts(text) {
        push(jwt);
    }

    // 4. JSON structure summary (object key count / array item count)
    if let Some(json_entity) = detect_json_summary(trimmed) {
        push(json_entity);
    }

    // 5. UUIDs
    for uuid_ent in detect_uuids(text) {
        push(uuid_ent);
    }

    // 6. URLs
    for url_ent in detect_urls(text) {
        push(url_ent);
    }

    // 7. Emails (`mailto:`)
    for email_ent in detect_emails(text) {
        push(email_ent);
    }

    // 8. Parcel tracking numbers (UPS / FedEx / USPS / DHL)
    let tracking_values: HashSet<String> = {
        let found = detect_tracking_numbers(text);
        let vals: HashSet<String> = found.iter().map(|e| e.value.clone()).collect();
        for ent in found {
            push(ent);
        }
        vals
    };

    // 9. Phone numbers (`tel:`) — exclude matches overlapping tracking numbers or UUIDs
    for phone_ent in detect_phones(text, &tracking_values) {
        push(phone_ent);
    }

    entities
}

fn extract_inspectable_text(record: &PasteRecord) -> Option<String> {
    if matches!(record.primary_type, PasteType::File | PasteType::Image) {
        return record.ocr_text.as_deref().map(truncate_utf8);
    }
    record.plain_text_preview().map(|s| truncate_utf8(&s))
}

fn truncate_utf8(s: &str) -> String {
    if s.len() <= MAX_DETECT_BYTES {
        return s.to_string();
    }
    let mut end = MAX_DETECT_BYTES;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// Formats HEX, OKLCH, and WCAG 2.1 contrast ratios against white and black.
pub fn format_color_metadata(color: &ColorInfo) -> String {
    let (ok_l, ok_c, ok_h) = srgb_to_oklch(color.r, color.g, color.b);
    let (cw, cb) = wcag_contrast_ratios(color.r, color.g, color.b);
    let grade = |r: f64| -> &'static str {
        if r >= 7.0 {
            "AAA"
        } else if r >= 4.5 {
            "AA"
        } else if r >= 3.0 {
            "AA Large"
        } else {
            "Fail"
        }
    };
    let oklch_str = if color.a < 255 {
        format!(
            "oklch({:.1}% {:.3} {:.1} / {:.0}%)",
            ok_l * 100.0,
            ok_c,
            ok_h,
            (color.a as f64 / 255.0) * 100.0
        )
    } else {
        format!("oklch({:.1}% {:.3} {:.1})", ok_l * 100.0, ok_c, ok_h)
    };
    serde_json::json!({
        "hex": color.hex,
        "rgb": format!("rgb({}, {}, {})", color.r, color.g, color.b),
        "alpha": color.a,
        "oklch": oklch_str,
        "wcag_white": format!("{cw:.2}:1 ({})", grade(cw)),
        "wcag_black": format!("{cb:.2}:1 ({})", grade(cb)),
    })
    .to_string()
}

fn build_color_entity(color: &ColorInfo) -> DetectedEntity {
    let (ok_l, ok_c, ok_h) = srgb_to_oklch(color.r, color.g, color.b);
    DetectedEntity {
        kind: DetectedEntityKind::Color,
        value: color.hex.clone(),
        label: format!(
            "{} · oklch({:.1}% {:.3} {:.1})",
            color.hex,
            ok_l * 100.0,
            ok_c,
            ok_h
        ),
        action_url: None,
        metadata: Some(format_color_metadata(color)),
    }
}

fn srgb_channel_to_linear(c: u8) -> f64 {
    let v = c as f64 / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// Björn Ottosson sRGB -> OKLCH conversion (`L` in `0..=1`, `C >= 0`, `H` in `0..360`).
pub fn srgb_to_oklch(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
    let lr = srgb_channel_to_linear(r);
    let lg = srgb_channel_to_linear(g);
    let lb = srgb_channel_to_linear(b);

    let l = 0.4122214708 * lr + 0.5363325363 * lg + 0.0514459929 * lb;
    let m = 0.2119034982 * lr + 0.6806995451 * lg + 0.1073969566 * lb;
    let s = 0.0883024619 * lr + 0.2817188376 * lg + 0.6299787005 * lb;

    let l_ = l.cbrt();
    let m_ = m.cbrt();
    let s_ = s.cbrt();

    let ok_l = (0.2104542553 * l_ + 0.7936177850 * m_ - 0.0040720468 * s_).clamp(0.0, 1.0);
    let ok_a = 1.9779984951 * l_ - 2.4285922050 * m_ + 0.4505937099 * s_;
    let ok_b = 0.0259040371 * l_ + 0.7827717662 * m_ - 0.8086757660 * s_;

    let chroma = (ok_a * ok_a + ok_b * ok_b).sqrt();
    let mut hue = ok_b.atan2(ok_a).to_degrees();
    if hue < 0.0 {
        hue += 360.0;
    }
    if chroma < 1e-4 {
        hue = 0.0;
    }
    (ok_l, chroma, hue)
}

/// Computes WCAG 2.1 contrast ratios `(vs_white, vs_black)` for an sRGB color.
pub fn wcag_contrast_ratios(r: u8, g: u8, b: u8) -> (f64, f64) {
    let lum = 0.2126 * srgb_channel_to_linear(r)
        + 0.7152 * srgb_channel_to_linear(g)
        + 0.0722 * srgb_channel_to_linear(b);
    let vs_white = (1.0 + 0.05) / (lum + 0.05);
    let vs_black = (lum + 0.05) / 0.05;
    (vs_white, vs_black)
}

fn decode_b64url_json(segment: &str) -> Option<serde_json::Value> {
    if segment.is_empty() || segment.len() > 16 * 1024 {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(segment)
        .or_else(|_| URL_SAFE.decode(segment))
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn detect_jwts(text: &str) -> Vec<DetectedEntity> {
    static RE_JWT: OnceLock<Regex> = OnceLock::new();
    let re = RE_JWT.get_or_init(|| {
        Regex::new(r"\b(eyJ[A-Za-z0-9_-]{4,})\.([A-Za-z0-9_-]{4,})\.([A-Za-z0-9_-]*)\b")
            .expect("valid jwt regex")
    });
    let mut out = Vec::new();
    let now_secs = now_unix_ms() / 1000;
    for caps in re.captures_iter(text).take(4) {
        let Some(full) = caps.get(0) else { continue };
        let Some(hdr_seg) = caps.get(1) else { continue };
        let Some(pay_seg) = caps.get(2) else { continue };
        let Some(header) = decode_b64url_json(hdr_seg.as_str()) else {
            continue;
        };
        let Some(payload) = decode_b64url_json(pay_seg.as_str()) else {
            continue;
        };
        if !header.is_object() || !payload.is_object() {
            continue;
        }
        let alg = header
            .get("alg")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown");
        let exp = payload.get("exp").and_then(|v| v.as_u64());
        let expired = exp.map(|e| e <= now_secs);
        let sub = payload.get("sub").and_then(|v| v.as_str());
        let iss = payload.get("iss").and_then(|v| v.as_str());
        let payload_keys: Vec<String> = payload
            .as_object()
            .map(|m| m.keys().take(16).cloned().collect())
            .unwrap_or_default();

        let status_suffix = match expired {
            Some(true) => " · expired",
            Some(false) => " · active",
            None => "",
        };
        let label = format!("JWT ({alg}){status_suffix}");
        let metadata = serde_json::json!({
            "alg": alg,
            "typ": header.get("typ").and_then(|v| v.as_str()),
            "header": header,
            "payload": payload,
            "payload_keys": payload_keys,
            "iss": iss,
            "sub": sub,
            "exp": exp,
            "expired": expired,
        })
        .to_string();

        out.push(DetectedEntity {
            kind: DetectedEntityKind::Jwt,
            value: full.as_str().to_string(),
            label,
            action_url: None,
            metadata: Some(metadata),
        });
    }
    out
}

fn detect_json_summary(trimmed: &str) -> Option<DetectedEntity> {
    if !((trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']')))
    {
        return None;
    }
    let val: serde_json::Value = serde_json::from_str(trimmed).ok()?;
    match val {
        serde_json::Value::Object(map) => {
            let count = map.len();
            let keys: Vec<String> = map.keys().take(8).cloned().collect();
            let label = if count == 1 {
                "JSON object (1 key)".to_string()
            } else {
                format!("JSON object ({count} keys)")
            };
            let meta = serde_json::json!({
                "kind": "object",
                "count": count,
                "keys": keys,
            })
            .to_string();
            Some(DetectedEntity {
                kind: DetectedEntityKind::Json,
                value: format!("json:object:{count}"),
                label,
                action_url: None,
                metadata: Some(meta),
            })
        }
        serde_json::Value::Array(arr) => {
            let count = arr.len();
            let label = if count == 1 {
                "JSON array (1 item)".to_string()
            } else {
                format!("JSON array ({count} items)")
            };
            let meta = serde_json::json!({
                "kind": "array",
                "count": count,
            })
            .to_string();
            Some(DetectedEntity {
                kind: DetectedEntityKind::Json,
                value: format!("json:array:{count}"),
                label,
                action_url: None,
                metadata: Some(meta),
            })
        }
        _ => None,
    }
}

fn detect_uuids(text: &str) -> Vec<DetectedEntity> {
    static RE_UUID: OnceLock<Regex> = OnceLock::new();
    let re = RE_UUID.get_or_init(|| {
        Regex::new(
            r"\b([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-8][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12})\b",
        )
        .expect("valid uuid regex")
    });
    let mut out = Vec::new();
    for m in re.find_iter(text).take(6) {
        let s = m.as_str();
        if let Ok(parsed) = uuid::Uuid::parse_str(s) {
            let version = parsed.get_version_num();
            out.push(DetectedEntity {
                kind: DetectedEntityKind::Uuid,
                value: s.to_string(),
                label: format!("UUID v{version}"),
                action_url: None,
                metadata: Some(format!("version:{version}")),
            });
        }
    }
    out
}

fn detect_urls(text: &str) -> Vec<DetectedEntity> {
    static RE_URL: OnceLock<Regex> = OnceLock::new();
    let re = RE_URL.get_or_init(|| {
        Regex::new(r#"(?i)\bhttps?://[^\s<>"'{}|\\^`\[\]]+"#).expect("valid url regex")
    });
    let mut out = Vec::new();
    for m in re.find_iter(text).take(6) {
        let cleaned = m
            .as_str()
            .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']']);
        let Some(after_scheme) = cleaned
            .strip_prefix("https://")
            .or_else(|| cleaned.strip_prefix("http://"))
            .or_else(|| cleaned.strip_prefix("HTTPS://"))
            .or_else(|| cleaned.strip_prefix("HTTP://"))
        else {
            continue;
        };
        let host = after_scheme
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("")
            .trim();
        if host.is_empty() || host.starts_with('.') {
            continue;
        }
        out.push(DetectedEntity {
            kind: DetectedEntityKind::Url,
            value: cleaned.to_string(),
            label: host.to_string(),
            action_url: Some(cleaned.to_string()),
            metadata: None,
        });
    }
    out
}

fn detect_emails(text: &str) -> Vec<DetectedEntity> {
    static RE_EMAIL: OnceLock<Regex> = OnceLock::new();
    let re = RE_EMAIL.get_or_init(|| {
        Regex::new(r"\b([A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,24})\b")
            .expect("valid email regex")
    });
    let mut out = Vec::new();
    for m in re.find_iter(text).take(6) {
        let email = m.as_str();
        out.push(DetectedEntity {
            kind: DetectedEntityKind::Email,
            value: email.to_string(),
            label: format!("Email {email}"),
            action_url: Some(format!("mailto:{email}")),
            metadata: None,
        });
    }
    out
}

fn detect_tracking_numbers(text: &str) -> Vec<DetectedEntity> {
    static RE_UPS: OnceLock<Regex> = OnceLock::new();
    static RE_USPS_LONG: OnceLock<Regex> = OnceLock::new();
    static RE_USPS_INTL: OnceLock<Regex> = OnceLock::new();
    static RE_FEDEX_LONG: OnceLock<Regex> = OnceLock::new();
    static RE_FEDEX_SHORT: OnceLock<Regex> = OnceLock::new();
    static RE_DHL_JD: OnceLock<Regex> = OnceLock::new();
    static RE_DHL_10: OnceLock<Regex> = OnceLock::new();

    let re_ups = RE_UPS.get_or_init(|| Regex::new(r"\b(1Z[0-9A-Z]{16})\b").expect("ups"));
    let re_usps_long = RE_USPS_LONG
        .get_or_init(|| Regex::new(r"\b((?:94|93|92|95)\d{18,20})\b").expect("usps long"));
    let re_usps_intl = RE_USPS_INTL
        .get_or_init(|| Regex::new(r"\b([A-Z]{2}\d{9}US)\b").expect("usps intl"));
    let re_fedex_long = RE_FEDEX_LONG
        .get_or_init(|| Regex::new(r"\b(96\d{18,20})\b").expect("fedex long"));
    let re_fedex_short = RE_FEDEX_SHORT
        .get_or_init(|| Regex::new(r"\b(\d{12}|\d{15})\b").expect("fedex short"));
    let re_dhl_jd = RE_DHL_JD.get_or_init(|| Regex::new(r"\b(JD\d{18})\b").expect("dhl jd"));
    let re_dhl_10 = RE_DHL_10.get_or_init(|| Regex::new(r"\b(\d{10})\b").expect("dhl 10"));

    let mut out = Vec::new();
    let lower = text.to_lowercase();
    let has_fedex_ctx = lower.contains("fedex")
        || lower.contains("tracking")
        || lower.contains("shipment")
        || lower.contains("parcel")
        || lower.contains("package");
    let has_dhl_ctx = lower.contains("dhl");

    for m in re_ups.find_iter(text).take(4) {
        let v = m.as_str();
        out.push(DetectedEntity {
            kind: DetectedEntityKind::TrackingNumber,
            value: v.to_string(),
            label: format!("UPS {v}"),
            action_url: Some(format!("https://www.ups.com/track?tracknum={v}")),
            metadata: Some("UPS".into()),
        });
    }
    for m in re_usps_long
        .find_iter(text)
        .chain(re_usps_intl.find_iter(text))
        .take(4)
    {
        let v = m.as_str();
        out.push(DetectedEntity {
            kind: DetectedEntityKind::TrackingNumber,
            value: v.to_string(),
            label: format!("USPS {v}"),
            action_url: Some(format!(
                "https://tools.usps.com/go/TrackConfirmAction?tLabels={v}"
            )),
            metadata: Some("USPS".into()),
        });
    }
    for m in re_fedex_long.find_iter(text).take(4) {
        let v = m.as_str();
        out.push(DetectedEntity {
            kind: DetectedEntityKind::TrackingNumber,
            value: v.to_string(),
            label: format!("FedEx {v}"),
            action_url: Some(format!(
                "https://www.fedex.com/fedextrack/?trknbr={v}"
            )),
            metadata: Some("FedEx".into()),
        });
    }
    if has_fedex_ctx {
        for m in re_fedex_short.find_iter(text).take(4) {
            let v = m.as_str();
            if out.iter().any(|e| e.value == v) {
                continue;
            }
            out.push(DetectedEntity {
                kind: DetectedEntityKind::TrackingNumber,
                value: v.to_string(),
                label: format!("FedEx {v}"),
                action_url: Some(format!(
                    "https://www.fedex.com/fedextrack/?trknbr={v}"
                )),
                metadata: Some("FedEx".into()),
            });
        }
    }
    for m in re_dhl_jd.find_iter(text).take(4) {
        let v = m.as_str();
        out.push(DetectedEntity {
            kind: DetectedEntityKind::TrackingNumber,
            value: v.to_string(),
            label: format!("DHL {v}"),
            action_url: Some(format!(
                "https://www.dhl.com/global-en/home/tracking.html?tracking-id={v}"
            )),
            metadata: Some("DHL".into()),
        });
    }
    if has_dhl_ctx {
        for m in re_dhl_10.find_iter(text).take(4) {
            let v = m.as_str();
            out.push(DetectedEntity {
                kind: DetectedEntityKind::TrackingNumber,
                value: v.to_string(),
                label: format!("DHL {v}"),
                action_url: Some(format!(
                    "https://www.dhl.com/global-en/home/tracking.html?tracking-id={v}"
                )),
                metadata: Some("DHL".into()),
            });
        }
    }
    out
}

fn detect_phones(text: &str, tracking_values: &HashSet<String>) -> Vec<DetectedEntity> {
    static RE_PHONE: OnceLock<Regex> = OnceLock::new();
    let re = RE_PHONE.get_or_init(|| {
        Regex::new(
            r"(?:^|[\s(:;,])((?:\+\d{1,3}[\s.-]?(?:\(\d{1,4}\)[\s.-]?)?|\(\d{3}\)[\s.-]?|\b\d{3}[\s.-])\d{3}[\s.-]\d{4}|\+\d{1,3}[\s.-]?\d{2,4}[\s.-]?\d{3,4}[\s.-]?\d{3,4})\b",
        )
        .expect("valid phone regex")
    });
    let mut out = Vec::new();
    for caps in re.captures_iter(text).take(6) {
        let Some(m) = caps.get(1) else { continue };
        let raw = m.as_str().trim();
        let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
        if !(7..=15).contains(&digits.len()) {
            continue;
        }
        // Avoid matching tracking numbers or date-like strings
        if tracking_values.contains(&digits) || tracking_values.contains(raw) {
            continue;
        }
        // Reject IP-like dotted quads (3 dots)
        if raw.matches('.').count() >= 3 {
            continue;
        }
        let tel_value = if raw.starts_with('+') {
            format!("+{digits}")
        } else {
            digits
        };
        out.push(DetectedEntity {
            kind: DetectedEntityKind::Phone,
            value: raw.to_string(),
            label: format!("Call {raw}"),
            action_url: Some(format!("tel:{tel_value}")),
            metadata: None,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use unisync_protocol::{DeviceId, HlcTimestamp, OtpChannel, OtpInfo, PasteRepresentation};
    use uuid::Uuid;

    fn make_rec(primary_type: PasteType, text: &str) -> PasteRecord {
        let dev = DeviceId([1; 16]);
        let hlc = HlcTimestamp::new(1_735_000_000_000, 0, dev);
        let bytes = text.as_bytes().to_vec();
        let (pt, is_code, lang, color) = if primary_type == PasteType::Text {
            crate::policy::classify_text(text)
        } else {
            (primary_type, false, None, None)
        };
        PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: dev,
            created_hlc: hlc,
            updated_hlc: hlc,
            copied_hlc: None,
            primary_type: pt,
            content_hash: *blake3::hash(&bytes).as_bytes(),
            representations: vec![PasteRepresentation {
                rep_type: pt,
                mime_type: "text/plain; charset=utf-8".into(),
                inline_data: Some(bytes.clone()),
                blob_ref: None,
                size_bytes: bytes.len() as u64,
            }],
            source_app_id: None,
            source_app_name: None,
            is_code_snippet: is_code,
            code_language: lang,
            color_info: color,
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

    #[test]
    fn classifies_all_six_smart_lenses_accurately() {
        // Codes (OTP)
        let mut otp_rec = make_rec(PasteType::Text, "482910");
        otp_rec.otp_info = Some(OtpInfo {
            code: "482910".into(),
            normalized_code: "482910".into(),
            service_name: Some("GitHub".into()),
            domain_hint: Some("github.com".into()),
            channel: OtpChannel::Sms,
            sender_label: Some("GitHub".into()),
            confidence: 95,
            consumed_at_ms: None,
            badge_expires_at_ms: None,
        });
        assert_eq!(classify_smart_lens(&otp_rec), SmartLens::Codes);

        // Media & Files
        assert_eq!(
            classify_smart_lens(&make_rec(PasteType::Image, "")),
            SmartLens::Media
        );
        assert_eq!(
            classify_smart_lens(&make_rec(PasteType::File, "")),
            SmartLens::Files
        );

        // Dev & Design: Color, Code, JSON, JWT, UUID
        assert_eq!(
            classify_smart_lens(&make_rec(PasteType::Text, "#4F46E5")),
            SmartLens::DevDesign
        );
        assert_eq!(
            classify_smart_lens(&make_rec(PasteType::Text, r#"{"a": 1, "b": 2}"#)),
            SmartLens::DevDesign
        );
        assert_eq!(
            classify_smart_lens(&make_rec(
                PasteType::Text,
                "550e8400-e29b-41d4-a716-446655440000"
            )),
            SmartLens::DevDesign
        );

        // Web & Contacts: URL, Email, Phone, TrackingNumber
        assert_eq!(
            classify_smart_lens(&make_rec(PasteType::Text, "https://github.com/unisync")),
            SmartLens::WebContacts
        );
        assert_eq!(
            classify_smart_lens(&make_rec(PasteType::Text, "Contact alice@example.com")),
            SmartLens::WebContacts
        );
        assert_eq!(
            classify_smart_lens(&make_rec(PasteType::Text, "Call +1 (415) 555-0199")),
            SmartLens::WebContacts
        );
        assert_eq!(
            classify_smart_lens(&make_rec(PasteType::Text, "UPS 1Z999AA10123456784")),
            SmartLens::WebContacts
        );

        // Notes & Docs
        assert_eq!(
            classify_smart_lens(&make_rec(
                PasteType::Text,
                "Remember to buy milk and coffee beans on the way home."
            )),
            SmartLens::Notes
        );
    }

    #[test]
    fn detects_jwt_json_uuid_color_tracking_email_phone_and_url() {
        // 1. JWT (locally decoded header + payload + expiry)
        let hdr = URL_SAFE_NO_PAD.encode(r#"{"alg":"HS256","typ":"JWT"}"#);
        let pay = URL_SAFE_NO_PAD.encode(r#"{"sub":"user_42","iss":"unisync","exp":1700000000}"#);
        let token = format!("{hdr}.{pay}.signature_placeholder");
        let jwt_rec = make_rec(PasteType::Text, &token);
        assert_eq!(classify_smart_lens(&jwt_rec), SmartLens::DevDesign);
        let ents = detect_entities(&jwt_rec);
        let jwt = ents
            .iter()
            .find(|e| e.kind == DetectedEntityKind::Jwt)
            .expect("jwt entity");
        assert!(jwt.label.contains("HS256"));
        assert!(jwt.label.contains("expired"));
        let meta: serde_json::Value =
            serde_json::from_str(jwt.metadata.as_deref().unwrap()).unwrap();
        assert_eq!(meta["sub"], "user_42");
        assert_eq!(meta["expired"], true);

        // 2. JSON object key count
        let json_rec = make_rec(PasteType::Text, r#"{"host":"localhost","port":8080,"tls":true}"#);
        let ents = detect_entities(&json_rec);
        let json = ents
            .iter()
            .find(|e| e.kind == DetectedEntityKind::Json)
            .expect("json entity");
        assert_eq!(json.label, "JSON object (3 keys)");

        // 3. Color OKLCH & WCAG contrast
        let color_rec = make_rec(PasteType::Text, "#4F46E5");
        let ents = detect_entities(&color_rec);
        let col = ents
            .iter()
            .find(|e| e.kind == DetectedEntityKind::Color)
            .expect("color entity");
        assert_eq!(col.value, "#4F46E5");
        assert!(col.label.contains("oklch("));
        let cmeta: serde_json::Value =
            serde_json::from_str(col.metadata.as_deref().unwrap()).unwrap();
        assert!(cmeta["wcag_white"].as_str().unwrap().contains("AA"));

        // 4. Multi-entity note: Email + Phone + URL + Tracking + UUID
        let mixed = make_rec(
            PasteType::Text,
            "Reach bob@unisync.org or +1 415-555-2671, track 1Z999AA10123456784 at https://ups.com/track (ref 550e8400-e29b-41d4-a716-446655440000)",
        );
        let ents = detect_entities(&mixed);
        assert!(ents.iter().any(|e| e.kind == DetectedEntityKind::Email
            && e.action_url.as_deref() == Some("mailto:bob@unisync.org")));
        assert!(ents.iter().any(|e| e.kind == DetectedEntityKind::Phone
            && e.action_url.as_deref() == Some("tel:+14155552671")));
        assert!(ents.iter().any(|e| e.kind == DetectedEntityKind::TrackingNumber
            && e.metadata.as_deref() == Some("UPS")));
        assert!(ents.iter().any(|e| e.kind == DetectedEntityKind::Url));
        assert!(ents.iter().any(|e| e.kind == DetectedEntityKind::Uuid));
    }
}
