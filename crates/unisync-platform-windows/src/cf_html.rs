//! Microsoft `CF_HTML` (`HTML Format`) parser and serializer.
//!
//! Windows browsers and Office apps exchange HTML over the clipboard wrapped in a
//! `Version:0.9` header with byte offsets (`StartHTML`, `EndHTML`, `StartFragment`, `EndFragment`).

/// Extracts the clean HTML fragment (or full HTML) from raw Windows `HTML Format` bytes.
///
/// Tolerates Win32 `GlobalSize` trailing NUL or garbage padding past `EndHTML`/`EndFragment`,
/// negative/zero placeholder offsets (e.g. `StartFragment:-1`), and multi-byte UTF-8 fragments.
pub fn parse_cf_html(raw: &[u8]) -> Option<String> {
    if raw.is_empty() {
        return None;
    }

    // Parse header using lossy UTF-8 so trailing non-UTF-8 heap padding after EndHTML
    // never prevents slicing valid UTF-8 fragment bytes.
    let header_scan_len = raw.len().min(1024);
    let header_text = String::from_utf8_lossy(&raw[..header_scan_len]);
    let mut start_frag: Option<usize> = None;
    let mut end_frag: Option<usize> = None;
    let mut start_html: Option<usize> = None;
    let mut end_html: Option<usize> = None;

    for line in header_text.lines().take(16) {
        if let Some(v) = line.strip_prefix("StartFragment:") {
            start_frag = v.trim().parse().ok();
        } else if let Some(v) = line.strip_prefix("EndFragment:") {
            end_frag = v.trim().parse().ok();
        } else if let Some(v) = line.strip_prefix("StartHTML:") {
            start_html = v.trim().parse().ok();
        } else if let Some(v) = line.strip_prefix("EndHTML:") {
            end_html = v.trim().parse().ok();
        }
    }

    if let (Some(s), Some(e)) = (start_frag, end_frag) {
        if s < e && e <= raw.len() {
            if let Ok(frag) = std::str::from_utf8(&raw[s..e]) {
                let cleaned = frag.trim_end_matches('\0');
                if !cleaned.is_empty() {
                    return Some(cleaned.to_string());
                }
            }
        }
    }
    if let (Some(s), Some(e)) = (start_html, end_html) {
        if s < e && e <= raw.len() {
            if let Ok(html) = std::str::from_utf8(&raw[s..e]) {
                let cleaned = html.trim_end_matches('\0');
                if !cleaned.is_empty() {
                    return Some(cleaned.to_string());
                }
            }
        }
    }

    // Fallback: trim at first NUL byte if present, then locate StartFragment/EndFragment comments.
    let trimmed_raw = match raw.iter().position(|&b| b == 0) {
        Some(pos) => &raw[..pos],
        None => raw,
    };
    let text = std::str::from_utf8(trimmed_raw).ok()?;
    if let (Some(s), Some(e)) = (
        text.find("<!--StartFragment-->"),
        text.find("<!--EndFragment-->"),
    ) {
        let start = s + "<!--StartFragment-->".len();
        if start < e {
            return Some(text[start..e].to_string());
        }
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

/// Wraps an HTML fragment in a valid Windows `CF_HTML` (`Version:0.9`) payload with exact byte offsets.
pub fn build_cf_html(fragment: &str) -> Vec<u8> {
    let prefix = "<html><body>\r\n<!--StartFragment-->";
    let suffix = "<!--EndFragment-->\r\n</body></html>";

    // Fixed-width 10-digit header template (total length = 105 bytes)
    let header_placeholder = format!(
        "Version:0.9\r\nStartHTML:{:010}\r\nEndHTML:{:010}\r\nStartFragment:{:010}\r\nEndFragment:{:010}\r\n",
        0, 0, 0, 0
    );
    let start_html = header_placeholder.len();
    let start_fragment = start_html + prefix.len();
    let end_fragment = start_fragment + fragment.len();
    let end_html = end_fragment + suffix.len();

    let header = format!(
        "Version:0.9\r\nStartHTML:{start_html:010}\r\nEndHTML:{end_html:010}\r\nStartFragment:{start_fragment:010}\r\nEndFragment:{end_fragment:010}\r\n"
    );
    let mut out = Vec::with_capacity(end_html + 1);
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(prefix.as_bytes());
    out.extend_from_slice(fragment.as_bytes());
    out.extend_from_slice(suffix.as_bytes());
    out.push(0); // NUL terminator expected by legacy Win32 consumers
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cf_html_roundtrip_exact_offsets() {
        let frag = "<b>Hello UniSync — 日本語!</b>";
        let cf = build_cf_html(frag);
        let parsed = parse_cf_html(&cf).expect("parse cf_html");
        assert_eq!(parsed, frag);
    }

    #[test]
    fn cf_html_tolerates_win32_global_heap_padding_and_invalid_utf8_tail() {
        let frag = "<p>Rich <em>formatted</em> text</p>";
        let mut cf = build_cf_html(frag);
        // Simulate Win32 GlobalSize rounding + uninitialized tail bytes past EndHTML
        cf.extend_from_slice(&[0x00, 0xFF, 0xFE, 0x80, 0x00]);
        let parsed = parse_cf_html(&cf).expect("parse cf_html with trailing garbage");
        assert_eq!(parsed, frag);
    }

    #[test]
    fn cf_html_falls_back_when_fragment_offsets_missing_or_empty() {
        let raw = b"Version:0.9\r\nStartHTML:-1\r\nEndHTML:-1\r\nStartFragment:0000000000\r\nEndFragment:0000000000\r\n<html><body><!--StartFragment--><span>Fallback</span><!--EndFragment--></body></html>\0\0";
        let parsed = parse_cf_html(raw).expect("fallback to StartFragment markers");
        assert_eq!(parsed, "<span>Fallback</span>");
    }
}
