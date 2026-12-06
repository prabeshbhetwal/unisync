//! Tier 4 Zero-Knowledge Offline Mailbox Relay for UniSync.
//!
//! Stores strictly opaque, client-encrypted `RelayEnvelope` blobs keyed by a blind
//! 32-byte `circle_routing_tag` (`BLAKE3(circle_id || epoch)`). The server cannot
//! decrypt clipboard payloads, filenames, device names, or source applications, and
//! enforces strict size caps, per-circle queue caps, and automatic TTL expiration.

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use tracing::{debug, info, warn};
use unisync_protocol::RelayEnvelope;

/// Maximum serialized JSON envelope body accepted by POST /v1/envelopes (2 MiB).
pub const MAX_ENVELOPE_BODY_BYTES: usize = 2 * 1024 * 1024;
/// Maximum HTTP header block size (16 KiB).
const MAX_HEADER_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone)]
pub struct RelayConfig {
    pub bind_addr: SocketAddr,
    pub bearer_token: Option<String>,
    pub max_envelopes_per_tag: usize,
    pub max_total_tags: usize,
    pub max_ttl_secs: u64,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            bind_addr: ([0, 0, 0, 0], 8787).into(),
            bearer_token: None,
            max_envelopes_per_tag: 256,
            max_total_tags: 10_000,
            max_ttl_secs: 7 * 24 * 60 * 60, // 7 days
        }
    }
}

#[derive(Default)]
struct MailboxStore {
    buckets: HashMap<[u8; 32], VecDeque<RelayEnvelope>>,
}

fn envelope_expires_at_ms(e: &RelayEnvelope) -> u64 {
    e.created_at_ms
        .saturating_add(e.ttl_secs.saturating_mul(1000))
}

impl MailboxStore {
    fn insert(
        &mut self,
        mut env: RelayEnvelope,
        now_ms: u64,
        max_per_tag: usize,
        max_total_tags: usize,
        max_ttl_secs: u64,
    ) -> Result<(), &'static str> {
        if env.ttl_secs == 0 {
            return Err("envelope TTL must be > 0");
        }
        if env.ttl_secs > max_ttl_secs {
            env.ttl_secs = max_ttl_secs;
        }
        if envelope_expires_at_ms(&env) <= now_ms {
            return Err("envelope already expired");
        }
        if !self.buckets.contains_key(&env.circle_routing_tag)
            && self.buckets.len() >= max_total_tags
        {
            self.evict_expired(now_ms);
            if self.buckets.len() >= max_total_tags {
                return Err("relay capacity reached");
            }
        }
        let q = self.buckets.entry(env.circle_routing_tag).or_default();
        // Deduplicate by envelope_id
        if q.iter().any(|e| e.envelope_id == env.envelope_id) {
            return Ok(());
        }
        q.push_back(env);
        while q.len() > max_per_tag {
            q.pop_front();
        }
        Ok(())
    }

    fn query(&mut self, tag: &[u8; 32], since_ms: u64, now_ms: u64) -> Vec<RelayEnvelope> {
        let Some(q) = self.buckets.get_mut(tag) else {
            return Vec::new();
        };
        q.retain(|e| envelope_expires_at_ms(e) > now_ms);
        q.iter()
            .filter(|e| e.created_at_ms >= since_ms)
            .cloned()
            .collect()
    }

    fn evict_expired(&mut self, now_ms: u64) -> usize {
        let mut removed = 0usize;
        self.buckets.retain(|_, q| {
            let before = q.len();
            q.retain(|e| envelope_expires_at_ms(e) > now_ms);
            removed += before - q.len();
            !q.is_empty()
        });
        removed
    }

    fn stats(&self) -> (usize, usize) {
        let total: usize = self.buckets.values().map(|q| q.len()).sum();
        (self.buckets.len(), total)
    }
}

pub struct RunningRelay {
    pub local_addr: SocketAddr,
    shutdown_tx: broadcast::Sender<()>,
}

impl RunningRelay {
    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(());
    }
}

/// Starts the zero-knowledge relay HTTP server on `config.bind_addr`.
pub async fn spawn_relay_server(config: RelayConfig) -> std::io::Result<RunningRelay> {
    let listener = TcpListener::bind(config.bind_addr).await?;
    let local_addr = listener.local_addr()?;
    let store = Arc::new(RwLock::new(MailboxStore::default()));
    let cfg = Arc::new(config);
    let (shutdown_tx, _) = broadcast::channel(8);

    // Periodic expired-envelope GC
    {
        let store_gc = store.clone();
        let mut stop = shutdown_tx.subscribe();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(60));
            loop {
                tokio::select! {
                    _ = stop.recv() => break,
                    _ = tick.tick() => {
                        let removed = store_gc.write().expect("store").evict_expired(now_ms());
                        if removed > 0 {
                            debug!("relay GC evicted {removed} expired envelopes");
                        }
                    }
                }
            }
        });
    }

    // Accept loop
    {
        let mut stop = shutdown_tx.subscribe();
        tokio::spawn(async move {
            info!("UniSync zero-knowledge relay listening on http://{local_addr}");
            loop {
                tokio::select! {
                    _ = stop.recv() => break,
                    accepted = listener.accept() => {
                        let Ok((stream, _peer)) = accepted else { continue; };
                        let store_c = store.clone();
                        let cfg_c = cfg.clone();
                        tokio::spawn(async move {
                            if let Err(e) = handle_http_conn(stream, store_c, cfg_c).await {
                                debug!("relay client error: {e}");
                            }
                        });
                    }
                }
            }
        });
    }

    Ok(RunningRelay {
        local_addr,
        shutdown_tx,
    })
}

async fn handle_http_conn(
    mut stream: TcpStream,
    store: Arc<RwLock<MailboxStore>>,
    cfg: Arc<RelayConfig>,
) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];

    // Read until end of HTTP headers (\r\n\r\n)
    let header_end = loop {
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
        if buf.len() > MAX_HEADER_BYTES {
            write_json_resp(&mut stream, 431, "Request Header Fields Too Large", r#"{"error":"headers too large"}"#).await?;
            return Ok(());
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
    };

    let header_str = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = header_str.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/").to_string();

    let mut content_length: usize = 0;
    let mut auth_header: Option<String> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if key == "content-length" {
                content_length = val.parse().unwrap_or(0);
            } else if key == "authorization" {
                auth_header = Some(val.to_string());
            }
        }
    }

    if content_length > MAX_ENVELOPE_BODY_BYTES {
        write_json_resp(&mut stream, 413, "Payload Too Large", r#"{"error":"payload too large"}"#).await?;
        return Ok(());
    }

    // Read remaining body bytes if any
    let body_start = header_end + 4;
    while buf.len() - body_start < content_length {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() - body_start > MAX_ENVELOPE_BODY_BYTES {
            write_json_resp(&mut stream, 413, "Payload Too Large", r#"{"error":"payload too large"}"#).await?;
            return Ok(());
        }
    }
    let body = &buf[body_start..(body_start + content_length).min(buf.len())];

    let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));

    // Unauthenticated health probe
    if method == "GET" && path == "/healthz" {
        let (tags, envelopes) = store.read().expect("store").stats();
        let json = serde_json::json!({
            "ok": true,
            "service": "unisync-relay",
            "zero_knowledge": true,
            "active_routing_tags": tags,
            "stored_envelopes": envelopes,
        })
        .to_string();
        write_json_resp(&mut stream, 200, "OK", &json).await?;
        return Ok(());
    }

    // Optional Bearer token authentication (constant-time comparison)
    if let Some(expected_tok) = &cfg.bearer_token {
        let provided = auth_header
            .as_deref()
            .and_then(|h| h.strip_prefix("Bearer "))
            .unwrap_or("");
        let ok: bool = provided.as_bytes().ct_eq(expected_tok.as_bytes()).into();
        if !ok {
            write_json_resp(&mut stream, 401, "Unauthorized", r#"{"error":"unauthorized"}"#).await?;
            return Ok(());
        }
    }

    match (method.as_str(), path) {
        ("POST", "/v1/envelopes") => {
            let env: RelayEnvelope = match serde_json::from_slice(body) {
                Ok(e) => e,
                Err(e) => {
                    warn!("rejected malformed relay envelope: {e}");
                    write_json_resp(&mut stream, 400, "Bad Request", r#"{"error":"invalid envelope JSON"}"#).await?;
                    return Ok(());
                }
            };
            let env_id = env.envelope_id.to_string();
            let res = store.write().expect("store").insert(
                env,
                now_ms(),
                cfg.max_envelopes_per_tag,
                cfg.max_total_tags,
                cfg.max_ttl_secs,
            );
            match res {
                Ok(()) => {
                    let resp = serde_json::json!({ "accepted": true, "envelope_id": env_id }).to_string();
                    write_json_resp(&mut stream, 202, "Accepted", &resp).await?;
                }
                Err(reason) => {
                    let resp = serde_json::json!({ "error": reason }).to_string();
                    write_json_resp(&mut stream, 429, "Too Many Requests", &resp).await?;
                }
            }
        }
        ("GET", p) if p.starts_with("/v1/envelopes/") => {
            let tag_hex = &p["/v1/envelopes/".len()..];
            let Ok(tag_bytes) = hex::decode(tag_hex) else {
                write_json_resp(&mut stream, 400, "Bad Request", r#"{"error":"invalid routing tag hex"}"#).await?;
                return Ok(());
            };
            if tag_bytes.len() != 32 {
                write_json_resp(&mut stream, 400, "Bad Request", r#"{"error":"routing tag must be 32 bytes"}"#).await?;
                return Ok(());
            }
            let mut tag = [0u8; 32];
            tag.copy_from_slice(&tag_bytes);

            let since_ms = parse_query_u64(query, "since_ms").unwrap_or(0);
            let list = store.write().expect("store").query(&tag, since_ms, now_ms());
            let json = serde_json::to_string(&list).unwrap_or_else(|_| "[]".into());
            write_json_resp(&mut stream, 200, "OK", &json).await?;
        }
        _ => {
            write_json_resp(&mut stream, 404, "Not Found", r#"{"error":"not found"}"#).await?;
        }
    }
    Ok(())
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn parse_query_u64(query: &str, key: &str) -> Option<u64> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return v.parse().ok();
            }
        }
    }
    None
}

async fn write_json_resp(
    stream: &mut TcpStream,
    code: u16,
    reason: &str,
    body: &str,
) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.flush().await
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use unisync_core::RelayClient;
    use unisync_protocol::{
        CircleId, DeviceId, HlcTimestamp, PasteRecord, PasteRepresentation, PasteType, WireMessage,
    };
    use uuid::Uuid;

    #[tokio::test]
    async fn zero_knowledge_relay_upload_auth_and_decrypt_roundtrip() {
        let token = "secret-relay-token-0123456789".to_string();
        let relay = spawn_relay_server(RelayConfig {
            bind_addr: ([127, 0, 0, 1], 0).into(),
            bearer_token: Some(token.clone()),
            ..Default::default()
        })
        .await
        .expect("spawn relay");

        let base_url = format!("http://{}", relay.local_addr);
        let circle_id = CircleId([0x42; 16]);
        let epoch = 3u64;
        let epoch_key = [0x9Au8; 32];

        let rec = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: DeviceId([0x11; 16]),
            created_hlc: HlcTimestamp::new(now_ms(), 1, DeviceId([0x11; 16])),
            updated_hlc: HlcTimestamp::new(now_ms(), 1, DeviceId([0x11; 16])),
            primary_type: PasteType::Text,
            content_hash: *blake3::hash(b"Offline encrypted clipboard secret!").as_bytes(),
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Text,
                mime_type: "text/plain; charset=utf-8".into(),
                inline_data: Some(b"Offline encrypted clipboard secret!".to_vec()),
                blob_ref: None,
                size_bytes: 35,
            }],
            source_app_id: None,
            source_app_name: Some("test".into()),
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags: vec!["offline".into()],
            ocr_text: None,
            url_title: None,
            total_size_bytes: 35,
            expires_at_ms: None,
            relay_seen: vec![DeviceId([0x11; 16])],
        };

        // 1. Unauthorized client is rejected with 401
        let bad_client = RelayClient::new(&base_url, Some("wrong-token".into()));
        let err = bad_client
            .upload_message(circle_id, epoch, &epoch_key, &WireMessage::PushPaste(rec.clone()), 600)
            .await
            .unwrap_err();
        assert!(matches!(err, unisync_core::RelayError::Status(401)));

        // 2. Authorized sender uploads encrypted envelope
        let client = RelayClient::new(&base_url, Some(token));
        let env = client
            .upload_message(circle_id, epoch, &epoch_key, &WireMessage::PushPaste(rec.clone()), 600)
            .await
            .expect("upload ok");
        // Verify plaintext is NOT leaked inside ciphertext
        let ct_str = String::from_utf8_lossy(&env.ciphertext);
        assert!(!ct_str.contains("Offline encrypted clipboard"));

        // 3. Authorized receiver polls & decrypts exact PasteRecord
        let polled = client
            .poll_messages(circle_id, epoch, &epoch_key, 0)
            .await
            .expect("poll ok");
        assert_eq!(polled.len(), 1);
        match &polled[0].1 {
            WireMessage::PushPaste(got) => {
                assert_eq!(got.id, rec.id);
                assert_eq!(
                    got.plain_text_preview().as_deref(),
                    Some("Offline encrypted clipboard secret!")
                );
            }
            other => panic!("unexpected wire message: {other:?}"),
        }

        // 4. Wrong circle epoch key decrypts 0 messages (AEAD rejects!)
        let wrong_key = [0x01u8; 32];
        let rejected = client
            .poll_messages(circle_id, epoch, &wrong_key, 0)
            .await
            .expect("poll ok");
        assert!(rejected.is_empty());

        relay.shutdown();
    }
}
