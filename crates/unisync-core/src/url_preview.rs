//! Safe, opt-in URL metadata (`<title>`) preview fetcher for UniSync.
//!
//! Only fetches public `http://` / `https://` URLs with strict SSRF protection
//! (blocking loopback, RFC1918, CGNAT, link-local, ULA, multicast, credentials, query strings,
//! and non-default ports across initial requests and redirects), plus strict size (64 KiB)
//! and timeout (3 s) limits.

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// Maximum bytes read from an HTML page when extracting `<title>` (64 KiB).
const MAX_PREVIEW_BYTES: usize = 64 * 1024;
/// Maximum HTTP redirect hops followed after validating each destination against SSRF rules.
const MAX_PREVIEW_REDIRECTS: usize = 3;

static PREVIEW_CLIENT: OnceLock<Option<reqwest::Client>> = OnceLock::new();

fn filter_public_addrs(addrs: Vec<SocketAddr>) -> std::io::Result<Vec<SocketAddr>> {
    if addrs.is_empty() || addrs.iter().any(|addr| !is_globally_routable_ip(addr.ip())) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "blocked non-public preview host address",
        ));
    }
    Ok(addrs)
}

/// Custom DNS resolver bound directly into `PREVIEW_CLIENT` so `reqwest` connects ONLY to
/// validated globally-routable IPs from a single resolution (eliminating DNS-rebinding TOCTOU).
struct PublicOnlyDnsResolver;

impl Resolve for PublicOnlyDnsResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?
                .collect();
            let validated = filter_public_addrs(addrs)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
            let iter: Addrs = Box::new(validated.into_iter());
            Ok(iter)
        })
    }
}

fn preview_client() -> Option<&'static reqwest::Client> {
    PREVIEW_CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(Duration::from_secs(3))
                .redirect(reqwest::redirect::Policy::none())
                .dns_resolver(Arc::new(PublicOnlyDnsResolver))
                .user_agent("UniSync/1.0 (+https://github.com/prabeshbhetwal/unisync)")
                .build()
                .ok()
        })
        .as_ref()
}

pub(crate) fn is_globally_routable_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_globally_routable_v4(v4),
        IpAddr::V6(v6) => is_globally_routable_v6(v6),
    }
}

fn is_globally_routable_v4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    let is_cgnat = o[0] == 100 && (o[1] & 0b1100_0000) == 64; // 100.64.0.0/10 (Tailscale/CGNAT)
    let is_benchmark = o[0] == 198 && (o[1] & 0xfe) == 18; // 198.18.0.0/15
    let is_this_network = o[0] == 0; // 0.0.0.0/8
    let is_reserved = o[0] >= 240; // 240.0.0.0/4
    !(v4.is_unspecified()
        || v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_broadcast()
        || v4.is_multicast()
        || v4.is_documentation()
        || is_cgnat
        || is_benchmark
        || is_this_network
        || is_reserved)
}

fn is_globally_routable_v6(v6: Ipv6Addr) -> bool {
    if let Some(v4) = v6.to_ipv4_mapped() {
        return is_globally_routable_v4(v4);
    }
    let s = v6.segments();
    let is_ipv4_compat = s[0] == 0 && s[1] == 0 && s[2] == 0 && s[3] == 0 && s[4] == 0 && s[5] == 0;
    let is_nat64_well_known =
        s[0] == 0x0064 && s[1] == 0xff9b && s[2] == 0 && s[3] == 0 && s[4] == 0 && s[5] == 0; // 64:ff9b::/96
    let is_nat64_local = s[0] == 0x0064 && s[1] == 0xff9b && s[2] == 0x0001; // 64:ff9b:1::/48
    let is_discard = s[0] == 0x0100 && s[1] == 0 && s[2] == 0 && s[3] == 0; // 100::/64
    let is_teredo = s[0] == 0x2001 && s[1] == 0x0000; // 2001::/32
    let is_6to4 = s[0] == 0x2002; // 2002::/16
    let is_ula = (s[0] & 0xfe00) == 0xfc00; // fc00::/7
    let is_link_local = (s[0] & 0xffc0) == 0xfe80; // fe80::/10
    let is_site_local = (s[0] & 0xffc0) == 0xfec0; // fec0::/10
    let is_doc = s[0] == 0x2001 && s[1] == 0x0db8; // 2001:db8::/32
    !(v6.is_unspecified()
        || v6.is_loopback()
        || v6.is_multicast()
        || is_ipv4_compat
        || is_nat64_well_known
        || is_nat64_local
        || is_discard
        || is_teredo
        || is_6to4
        || is_ula
        || is_link_local
        || is_site_local
        || is_doc)
}

fn is_disallowed_hostname(host: &str) -> bool {
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    lower.is_empty()
        || lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
        || lower.ends_with(".arpa")
        || lower.ends_with(".home")
        || lower.ends_with(".lan")
        || lower.ends_with(".corp")
        || lower.ends_with(".intranet")
}

/// Validates syntactic and static privacy/SSRF constraints on a URL before any DNS lookup.
pub(crate) fn validate_preview_url_static(raw: &str) -> Option<reqwest::Url> {
    let url = reqwest::Url::parse(raw.trim()).ok()?;
    if url.scheme() != "https" && url.scheme() != "http" {
        return None;
    }
    // Never fetch URLs containing embedded credentials, query tokens, or non-default ports.
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    if url.query().is_some() {
        return None;
    }
    if url.port().is_some() {
        return None;
    }
    let host = url.host_str()?;
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
        if !is_globally_routable_ip(ip) {
            return None;
        }
    } else if is_disallowed_hostname(host) {
        return None;
    }
    Some(url)
}

/// Fetches the HTML `<title>` of a public `http://` or `https://` URL with strict SSRF,
/// single-lookup DNS pinning, timeout, and byte-cap enforcement.
pub async fn fetch_url_title(url: &str) -> Option<String> {
    let mut current = validate_preview_url_static(url)?;
    let client = preview_client()?;

    let mut resp = None;
    for hop in 0..=MAX_PREVIEW_REDIRECTS {
        let candidate = client.get(current.clone()).send().await.ok()?;
        if let Some(remote) = candidate.remote_addr() {
            if !is_globally_routable_ip(remote.ip()) {
                return None;
            }
        }
        if candidate.status().is_redirection() {
            if hop == MAX_PREVIEW_REDIRECTS {
                return None;
            }
            let location = candidate
                .headers()
                .get(reqwest::header::LOCATION)?
                .to_str()
                .ok()?;
            let next = current.join(location).ok()?;
            current = validate_preview_url_static(next.as_str())?;
            continue;
        }
        resp = Some(candidate);
        break;
    }

    let mut resp = resp?;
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

    #[test]
    fn ssrf_blocks_private_ips_local_hosts_credentials_queries_and_ports() {
        for blocked in [
            "http://127.0.0.1/admin",
            "http://[::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://169.254.169.254/latest/meta-data/",
            "http://10.0.0.1/",
            "http://172.16.0.1/",
            "http://192.168.1.1/",
            "http://100.64.0.1/",
            "http://[fd7a:115c:a1e0::1]/",
            "http://[fe80::1]/",
            "http://[64:ff9b::127.0.0.1]/",
            "http://[64:ff9b:1::10.0.0.1]/",
            "http://[100::1]/",
            "http://[2001::1]/",
            "http://[2002:7f00:1::1]/",
            "http://[::127.0.0.1]/",
            "http://localhost/secret",
            "https://printer.local/",
            "https://intranet.internal/",
            "https://user:pass@example.com/",
            "https://example.com/reset?token=secret123",
            "https://example.com:8443/dashboard",
            "file:///etc/passwd",
        ] {
            assert!(
                validate_preview_url_static(blocked).is_none(),
                "expected preview URL to be blocked: {blocked}"
            );
        }

        assert!(validate_preview_url_static("https://github.com/prabeshbhetwal/unisync").is_some());
        assert!(validate_preview_url_static("https://93.184.216.34/docs").is_some());
        assert!(is_globally_routable_ip("93.184.216.34".parse().unwrap()));
        assert!(!is_globally_routable_ip("100.100.100.100".parse().unwrap()));
        assert!(!is_globally_routable_ip("224.0.0.1".parse().unwrap()));

        // Mixed public + private DNS response must be rejected as a whole.
        let pub_addr: SocketAddr = "93.184.216.34:443".parse().unwrap();
        let priv_addr: SocketAddr = "127.0.0.1:443".parse().unwrap();
        assert!(filter_public_addrs(vec![]).is_err());
        assert!(filter_public_addrs(vec![pub_addr, priv_addr]).is_err());
        assert_eq!(filter_public_addrs(vec![pub_addr]).unwrap(), vec![pub_addr]);
    }
}
