//! Tier 4 optional user-self-hosted zero-knowledge offline mailbox relay client.
//!
//! All payloads are encrypted client-side with `XChaCha20-Poly1305` (`RelayEnvelope`)
//! derived from the circle's epoch secret key. Native mailboxes also use the
//! devices' pairwise secret and a distinct routing tag for each direction.
//! The relay stores opaque ciphertext indexed by the routing tag.

use crate::clock::now_unix_ms;
use crate::crypto::{
    compute_relay_routing_tag, open_relay_envelope, seal_relay_envelope, CryptoError,
};
use serde::Deserialize;
use std::fmt;
use std::net::IpAddr;
use thiserror::Error;
use unisync_protocol::{CircleId, RelayEnvelope, WireMessage};

const MAX_RELAY_BODY_BYTES: usize = 9 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum RelayError {
    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("crypto error: {0}")]
    Crypto(#[from] CryptoError),
    #[error("relay rejected request with status {0}")]
    Status(u16),
    #[error("relay URL not configured")]
    NotConfigured,
}

#[derive(Deserialize)]
pub(crate) struct MailboxEntry {
    pub sequence: u64,
    pub envelope: RelayEnvelope,
}

/// Why a relay address should not be used, for the person who entered it. Settings refuse a new
/// address for this reason. One that is already saved keeps working, with a warning.
pub fn insecure_relay_reason(base_url: &str) -> Option<&'static str> {
    (!is_acceptable_relay_url(base_url)).then_some(
        "This relay address is not encrypted, so others on the way could read its token. Use an \
         https:// address.",
    )
}

/// Plain HTTP is acceptable only for this computer, a private network or a VPN address, where no
/// public network carries the token.
fn is_acceptable_relay_url(base_url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(base_url) else {
        // Requests to it fail with their own error.
        return true;
    };
    if url.scheme() != "http" {
        return true;
    }
    let host = url.host_str().unwrap_or_default();
    match host.trim_matches(['[', ']']).parse::<IpAddr>() {
        Ok(ip) => match ip.to_canonical() {
            IpAddr::V4(v4) => {
                let [a, b, ..] = v4.octets();
                v4.is_loopback()
                    || v4.is_private()
                    || v4.is_link_local()
                    || (a == 100 && (64..128).contains(&b))
            }
            IpAddr::V6(v6) => {
                v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local()
            }
        },
        Err(_) => {
            let host = host.trim_end_matches('.').to_ascii_lowercase();
            !host.contains('.')
                || [".localhost", ".local", ".lan", ".home.arpa", ".internal", ".ts.net"]
                    .iter()
                    .any(|suffix| host.ends_with(suffix))
        }
    }
}

#[derive(Clone)]
pub struct RelayClient {
    base_url: String,
    bearer_token: Option<String>,
    http: reqwest::Client,
}

impl fmt::Debug for RelayClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelayClient")
            .field("base_url", &self.base_url)
            .field(
                "bearer_token",
                &self.bearer_token.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

impl RelayClient {
    pub fn new(base_url: impl Into<String>, bearer_token: Option<String>) -> Self {
        let base_url = base_url.into().trim_end_matches('/').to_string();
        if let Some(reason) = insecure_relay_reason(&base_url) {
            tracing::warn!("{reason}");
        }
        Self {
            base_url,
            bearer_token,
            http: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(3))
                .timeout(std::time::Duration::from_secs(5))
                .build()
                .expect("relay client"),
        }
    }

    /// Encrypts `msg` into a zero-knowledge `RelayEnvelope` and POSTs it to `/v1/envelopes`.
    pub async fn upload_message(
        &self,
        circle_id: CircleId,
        epoch: u64,
        circle_secret_epoch_key: &[u8; 32],
        msg: &WireMessage,
        ttl_secs: u64,
    ) -> Result<RelayEnvelope, RelayError> {
        let env = seal_relay_envelope(
            circle_id,
            epoch,
            circle_secret_epoch_key,
            msg,
            now_unix_ms(),
            ttl_secs,
        )?;
        self.upload_envelope(&env).await?;
        Ok(env)
    }

    pub(crate) async fn upload_envelope(&self, envelope: &RelayEnvelope) -> Result<(), RelayError> {
        let url = format!("{}/v1/envelopes", self.base_url);
        let mut req = self.http.post(&url).json(envelope);
        if let Some(tok) = &self.bearer_token {
            req = req.bearer_auth(tok);
        }
        let resp = req.send().await?;
        if !resp.status().is_success() {
            return Err(RelayError::Status(resp.status().as_u16()));
        }
        Ok(())
    }

    pub(crate) fn checkpoint_key(&self, tag: &str) -> String {
        format!("{}/{tag}", self.base_url)
    }

    /// Sequence numbers are allocated by the relay upon persistence.
    pub(crate) async fn poll_mailbox(
        &self,
        tag: &str,
        after_seq: u64,
    ) -> Result<Vec<MailboxEntry>, RelayError> {
        let url = format!(
            "{}/v1/mailboxes/{tag}?after_seq={after_seq}&limit=8",
            self.base_url
        );
        let mut req = self.http.get(url);
        if let Some(token) = &self.bearer_token {
            req = req.bearer_auth(token);
        }
        let response = req.send().await?;
        if !response.status().is_success() {
            return Err(RelayError::Status(response.status().as_u16()));
        }
        // Limit the response even when the server omits Content-Length.
        let mut response = response;
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if body.len().saturating_add(chunk.len()) > MAX_RELAY_BODY_BYTES {
                return Err(RelayError::Status(413));
            }
            body.extend_from_slice(&chunk);
        }
        let entries: Vec<MailboxEntry> =
            serde_json::from_slice(&body).map_err(|_| RelayError::Status(502))?;
        if entries.len() > 8
            || entries
                .first()
                .is_some_and(|entry| entry.sequence <= after_seq)
            || entries
                .last()
                .is_some_and(|entry| entry.sequence > i64::MAX as u64)
            || entries
                .windows(2)
                .any(|pair| pair[0].sequence >= pair[1].sequence)
        {
            return Err(RelayError::Status(502));
        }
        Ok(entries)
    }

    /// Polls `/v1/envelopes/<routing_tag_hex>?since_ms=<ms>` and decrypts valid circle messages.
    pub async fn poll_messages(
        &self,
        circle_id: CircleId,
        epoch: u64,
        circle_secret_epoch_key: &[u8; 32],
        since_ms: u64,
    ) -> Result<Vec<(RelayEnvelope, WireMessage)>, RelayError> {
        let tag_hex = hex::encode(compute_relay_routing_tag(circle_id, epoch));
        let url = format!(
            "{}/v1/envelopes/{tag_hex}?since_ms={since_ms}",
            self.base_url
        );
        let mut req = self.http.get(&url);
        if let Some(tok) = &self.bearer_token {
            req = req.bearer_auth(tok);
        }
        let mut resp = req.send().await?;
        if !resp.status().is_success() {
            return Err(RelayError::Status(resp.status().as_u16()));
        }
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await? {
            if body.len().saturating_add(chunk.len()) > MAX_RELAY_BODY_BYTES {
                return Err(RelayError::Status(413));
            }
            body.extend_from_slice(&chunk);
        }
        let envelopes: Vec<RelayEnvelope> =
            serde_json::from_slice(&body).map_err(|_| RelayError::Status(502))?;
        let mut decoded = Vec::new();
        for env in envelopes {
            if let Ok(msg) = open_relay_envelope(circle_id, circle_secret_epoch_key, &env) {
                decoded.push((env, msg));
            }
        }
        Ok(decoded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_http_is_limited_to_private_addresses() {
        for url in [
            "https://relay.example.com",
            "http://127.0.0.1:8787",
            "http://localhost:8787",
            "http://[::1]:8787",
            "http://192.168.1.20:8787",
            "http://100.101.102.103:8787",
            "http://[fd7a:115c:a1e0::1]:8787",
            "http://nas:8787",
            "http://nas.local:8787",
            "http://nas.tail1234.ts.net:8787",
        ] {
            assert!(is_acceptable_relay_url(url), "{url}");
        }
        for url in [
            "http://relay.example.com",
            "http://203.0.113.5:8787",
            "http://100.128.0.1:8787",
            "http://[2001:db8::1]:8787",
            "HTTP://relay.example.com",
        ] {
            assert!(!is_acceptable_relay_url(url), "{url}");
            assert!(insecure_relay_reason(url).unwrap().contains("https://"));
        }
    }
}
