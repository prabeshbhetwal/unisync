//! Safe, opt-in URL metadata (`<title>`) preview fetcher for UniSync.
//!
//! Only fetches `http://` / `https://` URLs with strict size (64 KiB) and timeout (3 s) limits
//! so copying a URL automatically displays its clean page title (like CrossPaste) without
//! ever downloading large pages or hanging clipboard capture.

use std::time::Duration;

/// Maximum bytes read from an HTML page when extracting `<title>` (64 KiB).
const MAX_PREVIEW_BYTES: usize = 64 * 1024;

/// Fetches the HTML `<title>` of a public `http://` or `https://` URL with strict timeout & byte cap.
pub async fn fetch_url_title(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return None;
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .redirect(reqwest::redirect::Policy::limited(3))
        .user_agent("UniSync/1.0 (+https://github.com/prabeshbhetwal/unisync)")
        .build()
        .ok()?;

    let mut resp = client.get(trimmed).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }

    if let Some(ct) = resp.headers().get(reqwest::header::CONTENT_TYPE) {
        if let Ok(ct_str) = ct.to_str() {
            let lower = ct_str.to_ascii_lowercase();
            if !lower.contains("text/html") && !lower.contains("application/xhtml") {
                return None;
            }
        }
    }

    let mut buf = Vec::with_capacity(8192);
    while let Ok(Some(chunk)) = resp.chunk().await {
        let take = chunk.len().min(MAX_PREVIEW_BYTES.saturating_sub(buf.len()));
        buf.extend_from_slice(&chunk[..take]);
        if buf.len() >= MAX_PREVIEW_BYTES {
            break;
        }
        // Early stop once closing </title> or </head> is already in buffer
        if let Ok(s) = std::str::from_utf8(&buf) {
            let lower = s.to_ascii_lowercase();
            if lower.contains("</title>") || lower.contains("</head>") {
                break;
            }
        }
    }

    let html = String::from_utf8_lossy(&buf);
    extract_html_title(&html)
}

/// Extracts and cleans the `<title>` text from raw HTML.
pub fn extract_html_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let after = &html[start..];
    let gt = after.find('>')?;
    let content = &after[gt + 1..];
    let content_lower = content.to_ascii_lowercase();
    let end = content_lower.find("</title>")?;
    let raw = content[..end].trim();
    if raw.is_empty() {
        return None;
    }
    let decoded = decode_basic_entities(raw);
    let normalized: String = decoded.split_whitespace().collect::<Vec<_>>().join(" ");
    let clipped: String = normalized.chars().take(160).collect();
    if clipped.is_empty() {
        None
    } else {
        Some(clipped)
    }
}

fn decode_basic_entities(input: &str) -> String {
    input
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&#x27;", "'")
        .replace("&mdash;", "—")
        .replace("&ndash;", "–")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_and_cleans_html_title() {
        let html = r#"<!doctype html><html><head><title>  UniSync &amp; Cross-Device   Clipboard  </title></head><body>Hi</body></html>"#;
        assert_eq!(
            extract_html_title(html).as_deref(),
            Some("UniSync & Cross-Device Clipboard")
        );
    }
}
