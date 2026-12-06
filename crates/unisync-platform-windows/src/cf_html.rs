//! Microsoft `CF_HTML` (`HTML Format`) parser and serializer.
//!
//! Windows browsers and Office apps exchange HTML over the clipboard wrapped in a
//! `Version:0.9` header with byte offsets (`StartHTML`, `EndHTML`, `StartFragment`, `EndFragment`).

/// Extracts the clean HTML fragment (or full HTML) from raw Windows `HTML Format` bytes.
pub fn parse_cf_html(raw: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(raw).ok()?;
    let mut start_frag: Option<usize> = None;
    let mut end_frag: Option<usize> = None;
    let mut start_html: Option<usize> = None;
    let mut end_html: Option<usize> = None;

    for line in text.lines().take(12) {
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
        if s <= e && e <= raw.len() {
            if let Ok(frag) = std::str::from_utf8(&raw[s..e]) {
                return Some(frag.to_string());
            }
        }
    }
    if let (Some(s), Some(e)) = (start_html, end_html) {
        if s <= e && e <= raw.len() {
            if let Ok(html) = std::str::from_utf8(&raw[s..e]) {
                return Some(html.to_string());
            }
        }
    }
    // Fallback: locate StartFragment marker comments or return trimmed raw text
    if let (Some(s), Some(e)) = (
        text.find("<!--StartFragment-->"),
        text.find("<!--EndFragment-->"),
    ) {
        let start = s + "<!--StartFragment-->".len();
        if start <= e {
            return Some(text[start..e].to_string());
        }
    }
    Some(text.trim_end_matches('\0').to_string())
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
}
