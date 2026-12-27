//! Microsoft `CF_HTML` (`HTML Format`) parser and serializer.
//!
//! Windows browsers and Office apps exchange HTML over the clipboard wrapped in a
//! `Version:0.9` header with byte offsets (`StartHTML`, `EndHTML`, `StartFragment`, `EndFragment`).

const MAX_CF_HTML_HEADER_SCAN_BYTES: usize = 8192;
const MAX_CF_HTML_HEADER_LINES: usize = 64;
const START_FRAGMENT: &str = "<!--StartFragment-->";
const END_FRAGMENT: &str = "<!--EndFragment-->";

/// Extracts Windows clipboard HTML and preserves context such as table wrappers and styles.
///
/// Tolerates Win32 `GlobalSize` trailing NUL or garbage padding past `EndHTML`/`EndFragment`,
/// long `SourceURL:` headers (up to 8 KiB), case-insensitive header keys, negative/zero
/// placeholder offsets (e.g. `StartFragment:-1`), and multi-byte UTF-8 fragments.
pub fn parse_cf_html(raw: &[u8]) -> Option<String> {
    if raw.is_empty() {
        return None;
    }

    // Parse header using lossy UTF-8 so trailing non-UTF-8 heap padding after EndHTML
    // never prevents slicing valid UTF-8 fragment bytes.
    let header_scan_len = raw.len().min(MAX_CF_HTML_HEADER_SCAN_BYTES);
    let header_text = String::from_utf8_lossy(&raw[..header_scan_len]);
    let mut start_frag: Option<usize> = None;
    let mut end_frag: Option<usize> = None;
    let mut start_html: Option<usize> = None;
    let mut end_html: Option<usize> = None;
    let mut saw_cf_header = false;

    for line in header_text.lines().take(MAX_CF_HTML_HEADER_LINES) {
        let trimmed = line.trim();
        if trimmed.starts_with('<') {
            break;
        }
        let Some((key, val)) = trimmed.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();
        if key.eq_ignore_ascii_case("Version") {
            saw_cf_header = true;
        } else if key.eq_ignore_ascii_case("StartFragment") {
            saw_cf_header = true;
            start_frag = val.parse().ok();
        } else if key.eq_ignore_ascii_case("EndFragment") {
            saw_cf_header = true;
            end_frag = val.parse().ok();
        } else if key.eq_ignore_ascii_case("StartHTML") {
            saw_cf_header = true;
            start_html = val.parse().ok();
        } else if key.eq_ignore_ascii_case("EndHTML") {
            saw_cf_header = true;
            end_html = val.parse().ok();
        }
    }

    if let (Some(s), Some(e)) = (start_frag, end_frag) {
        if s < e && e <= raw.len() {
            if let Ok(frag) = std::str::from_utf8(&raw[s..e]) {
                let cleaned = frag.trim_end_matches('\0');
                if !cleaned.is_empty() {
                    if let (Some(html_start), Some(html_end)) = (start_html, end_html) {
                        if html_start <= s && e <= html_end && html_end <= raw.len() {
                            if let (Ok(before), Ok(after)) = (
                                std::str::from_utf8(&raw[html_start..s]),
                                std::str::from_utf8(&raw[e..html_end]),
                            ) {
                                let before = retain_clipboard_context(strip_start_comment(before));
                                let after = strip_end_comment(after).trim_end_matches('\0');
                                if !trivial_context(&before, after) {
                                    return Some(format!(
                                        "{before}{START_FRAGMENT}{cleaned}{END_FRAGMENT}{after}"
                                    ));
                                }
                            }
                        }
                    }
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
                        return Some(retain_clipboard_context(cleaned).into_owned());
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

    // Never leak raw CF_HTML metadata headers (`Version:0.9\r\nStartHTML:...`) as HTML content.
    if saw_cf_header {
        let markup_start = text.find('<')?;
        let candidate = text[markup_start..].trim();
        return (!candidate.is_empty()).then(|| retain_clipboard_context(candidate).into_owned());
    }

    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

fn strip_start_comment(before: &str) -> &str {
    if let Some((prefix, tail)) = before.rsplit_once("<!--StartFragment") {
        if tail.trim() == "-->" {
            return prefix;
        }
    }
    before
}

fn strip_end_comment(after: &str) -> &str {
    if let Some(tail) = after.strip_prefix("<!--EndFragment") {
        if let Some((space, suffix)) = tail.split_once("-->") {
            if space.trim().is_empty() {
                return suffix;
            }
        }
    }
    after
}

fn trivial_context(before: &str, after: &str) -> bool {
    let before = before.split_whitespace().collect::<String>();
    let after = after.split_whitespace().collect::<String>();
    (before.is_empty() && after.is_empty())
        || (before.eq_ignore_ascii_case("<html><body>")
            && after.eq_ignore_ascii_case("</body></html>"))
}

fn find_opening_tag(lowercase_html: &str, prefix: &str) -> Option<usize> {
    lowercase_html.match_indices(prefix).find_map(|(start, _)| {
        lowercase_html
            .as_bytes()
            .get(start + prefix.len())
            .filter(|byte| **byte == b'>' || byte.is_ascii_whitespace())
            .map(|_| start)
    })
}

fn retain_clipboard_context(html: &str) -> std::borrow::Cow<'_, str> {
    let lower = html.to_ascii_lowercase();
    let Some(head_start) = find_opening_tag(&lower, "<head") else {
        return html.into();
    };
    let Some(head_end) = lower[head_start..].find("</head>").map(|end| head_start + end) else {
        return find_opening_tag(&lower[head_start..], "<body").map_or_else(
            || html.into(),
            |start| format!("{}{}", &html[..head_start], &html[head_start + start..]).into(),
        );
    };
    let mut context = html[..head_start].to_owned();
    let mut remaining = head_start;
    let mut has_style = false;
    while let Some(style_start) = find_opening_tag(&lower[remaining..head_end], "<style")
        .map(|start| remaining + start)
    {
        let Some(style_end) = lower[style_start..head_end]
            .find("</style>")
            .map(|end| style_start + end + "</style>".len())
        else {
            break;
        };
        if !lower[style_start..style_end].contains("file:") {
            if !has_style {
                context.push_str("<head>");
                has_style = true;
            }
            context.push_str(&html[style_start..style_end]);
        }
        remaining = style_end;
    }
    if has_style {
        context.push_str("</head>");
    }
    context.push_str(&html[head_end + "</head>".len()..]);
    context.into()
}

fn html_parts(html: &str) -> (&str, &str, &str) {
    if let Some((before, rest)) = html.split_once(START_FRAGMENT) {
        if let Some((inner, after)) = rest.split_once(END_FRAGMENT) {
            return (before, inner, after);
        }
    }
    // Keep an existing document's head and body attributes while selecting its body contents.
    let lower = html.to_ascii_lowercase();
    if let Some(body) = lower.find("<body") {
        if let (Some(open), Some(close)) = (lower[body..].find('>'), lower.rfind("</body>")) {
            let start = body + open + 1;
            if start < close {
                return (&html[..start], &html[start..close], &html[close..]);
            }
        }
    }
    ("<html><body>\r\n", html, "\r\n</body></html>")
}

/// Wraps an HTML fragment in a valid Windows `CF_HTML` (`Version:0.9`) payload with exact byte offsets.
pub fn build_cf_html(fragment: &str) -> Vec<u8> {
    let (before, inner, after) = html_parts(fragment);

    // Fixed-width 10-digit header template (total length = 105 bytes)
    let header_placeholder = format!(
        "Version:0.9\r\nStartHTML:{:010}\r\nEndHTML:{:010}\r\nStartFragment:{:010}\r\nEndFragment:{:010}\r\n",
        0, 0, 0, 0
    );
    let start_html = header_placeholder.len();
    let start_fragment = start_html + before.len() + START_FRAGMENT.len();
    let end_fragment = start_fragment + inner.len();
    let end_html = end_fragment + END_FRAGMENT.len() + after.len();

    let header = format!(
        "Version:0.9\r\nStartHTML:{start_html:010}\r\nEndHTML:{end_html:010}\r\nStartFragment:{start_fragment:010}\r\nEndFragment:{end_fragment:010}\r\n"
    );
    let mut out = Vec::with_capacity(end_html + 1);
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(before.as_bytes());
    out.extend_from_slice(START_FRAGMENT.as_bytes());
    out.extend_from_slice(inner.as_bytes());
    out.extend_from_slice(END_FRAGMENT.as_bytes());
    out.extend_from_slice(after.as_bytes());
    out.push(0); // NUL terminator expected by legacy Win32 consumers
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cf_html_discards_empty_wrappers_and_private_head_metadata() {
        let basic = build_cf_html("ordinary selection");
        assert_eq!(parse_cf_html(&basic).as_deref(), Some("ordinary selection"));

        let source = concat!(
            "<html>\r\n<head><link href=\"file:///C:/Users/example/private.css\">",
            "<style>@import url(file:///C:/Users/example/private.css);</style>",
            "<style>td{color:red}</style></head>\r\n<body>",
            "<!--StartFragment--><td>selection</td><!--EndFragment-->",
            "</body>\r\n</html>",
        );
        let fragment = parse_cf_html(&build_cf_html(source)).unwrap();
        assert!(fragment.contains("<style>td{color:red}</style>"));
        assert!(!fragment.contains("file:"));
        assert!(!fragment.contains("<link"));

        let incomplete = "<html><head><link href=\"file:///private\"><body class=\"doc\"><p>Keep this</p></body></html>";
        let parsed = parse_cf_html(&build_cf_html(incomplete)).unwrap();
        assert!(parsed.contains("<body class=\"doc\">"));
        assert!(parsed.contains("<p>Keep this</p>"));
        assert!(!parsed.contains("file:"));
    }

    #[test]
    fn cf_html_preserves_table_context_and_selected_utf8_fragment() {
        let html = concat!(
            "<html><head><style>td{color:red}</style></head><body><table class=\"grid\"><tr>",
            "<!--StartFragment--><td>日本語</td><!--EndFragment-->",
            "</tr></table></body></html>"
        );
        let raw = build_cf_html(html);
        let captured = parse_cf_html(&raw).expect("HTML with context");
        assert_eq!(captured, html);
        assert_eq!(build_cf_html(&captured), raw);
    }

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

    #[test]
    fn cf_html_handles_long_source_url_header_beyond_1024_bytes() {
        let long_url = format!("https://docs.example.com/document/d/{}", "a".repeat(1600));
        let prefix = "<html><body><!--StartFragment-->";
        let frag = "<strong>Long SourceURL Works</strong>";
        let suffix = "<!--EndFragment--></body></html>";
        let header_placeholder = format!(
            "Version:0.9\r\nSourceURL:{long_url}\r\nstarthtml:{:010}\r\nendhtml:{:010}\r\nstartfragment:{:010}\r\nendfragment:{:010}\r\n",
            0, 0, 0, 0
        );
        let start_html = header_placeholder.len();
        let start_fragment = start_html + prefix.len();
        let end_fragment = start_fragment + frag.len();
        let end_html = end_fragment + suffix.len();
        let raw = format!(
            "Version:0.9\r\nSourceURL:{long_url}\r\nstarthtml:{start_html:010}\r\nendhtml:{end_html:010}\r\nstartfragment:{start_fragment:010}\r\nendfragment:{end_fragment:010}\r\n{prefix}{frag}{suffix}\0"
        );
        assert_eq!(parse_cf_html(raw.as_bytes()).as_deref(), Some(frag));
    }

    #[test]
    fn cf_html_never_leaks_raw_headers_when_offsets_invalid() {
        let header_only = b"Version:0.9\r\nStartHTML:999999\r\nEndHTML:999999\r\nStartFragment:0\r\nEndFragment:0\r\n";
        assert_eq!(parse_cf_html(header_only), None);

        let broken_offsets_with_html = b"Version:0.9\r\nStartHTML:999999\r\nEndHTML:999999\r\n<div>Actual HTML</div>";
        assert_eq!(
            parse_cf_html(broken_offsets_with_html).as_deref(),
            Some("<div>Actual HTML</div>")
        );
    }

    #[test]
    fn build_cf_html_avoids_double_wrapping_full_html_documents() {
        let full_doc = "<html><head><meta charset=\"utf-8\"></head><body class=\"doc\"><p>From macOS</p></body></html>";
        let cf = build_cf_html(full_doc);
        let text = std::str::from_utf8(&cf[..cf.len() - 1]).expect("utf8");
        assert_eq!(text.matches("<html").count(), 1);
        let restored = parse_cf_html(&cf).expect("HTML with original document context");
        assert_eq!(
            restored.replace(START_FRAGMENT, "").replace(END_FRAGMENT, ""),
            "<html><body class=\"doc\"><p>From macOS</p></body></html>"
        );
    }
}
