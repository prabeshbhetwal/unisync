//! Opt-in, local-only IMAP email OTP bridge.
//!
//! Security & privacy invariants:
//! - Disabled by default (strictly opt-in).
//! - Connects directly to the user's IMAP server over TLS (`rustls` + `webpki-roots`).
//!   Plaintext TCP is permitted ONLY to loopback hosts (`127.0.0.1`, `::1`, `localhost`) for
//!   local tests or local mail proxies (e.g. Proton Mail Bridge).
//! - Reads unseen email headers and bounded text previews exclusively via `BODY.PEEK[...]`
//!   so the `\Seen` / unread flag is NEVER flipped in the user's inbox.
//! - Runs `crate::otp::extract_otp` strictly in memory and NEVER persists email bodies to disk.

use crate::clock::now_unix_ms;
use crate::otp::OtpCaptureInput;
#[allow(deprecated)]
use rustls::crypto::ring::default_provider;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use serde::{Deserialize, Serialize};
use std::collections::{HashSet, VecDeque};
use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio_rustls::TlsConnector;
use tracing::{debug, warn};
use unisync_protocol::OtpChannel;

const IMAP_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const IMAP_CMD_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_IMAP_LINE_BYTES: usize = 32 * 1024;
const MAX_IMAP_LITERAL_BYTES: usize = 64 * 1024;
const MAX_IMAP_RESPONSE_LINES: usize = 256;
const MAX_SEEN_UID_CACHE: usize = 512;
const MAX_UNSEEN_CHECK_PER_POLL: usize = 10;

#[derive(Debug, Error)]
pub enum ImapError {
    #[error("invalid IMAP configuration: {0}")]
    InvalidConfig(String),
    #[error("IMAP connection failed: {0}")]
    Connection(String),
    #[error("IMAP TLS error: {0}")]
    Tls(String),
    #[error("IMAP authentication failed: {0}")]
    Auth(String),
    #[error("IMAP protocol error: {0}")]
    Protocol(String),
    #[error("IMAP operation timed out")]
    Timeout,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

fn default_imap_port() -> u16 {
    993
}

fn default_mailbox() -> String {
    "INBOX".to_string()
}

fn default_poll_interval_secs() -> u64 {
    15
}

fn default_true() -> bool {
    true
}

/// Configuration for the opt-in local-only IMAP email OTP watcher.
///
/// `Debug` output always redacts `password`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImapOtpConfig {
    #[serde(default)]
    pub enabled: bool,
    pub host: String,
    #[serde(default = "default_imap_port")]
    pub port: u16,
    pub username: String,
    pub password: String,
    #[serde(default = "default_mailbox")]
    pub mailbox: String,
    #[serde(default = "default_poll_interval_secs")]
    pub poll_interval_secs: u64,
    #[serde(default = "default_true")]
    pub use_idle: bool,
    #[serde(default = "default_true")]
    pub use_tls: bool,
}

impl Default for ImapOtpConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: String::new(),
            port: default_imap_port(),
            username: String::new(),
            password: String::new(),
            mailbox: default_mailbox(),
            poll_interval_secs: default_poll_interval_secs(),
            use_idle: true,
            use_tls: true,
        }
    }
}

impl fmt::Debug for ImapOtpConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImapOtpConfig")
            .field("enabled", &self.enabled)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field(
                "password",
                &if self.password.is_empty() {
                    "<empty>"
                } else {
                    "<redacted>"
                },
            )
            .field("mailbox", &self.mailbox)
            .field("poll_interval_secs", &self.poll_interval_secs)
            .field("use_idle", &self.use_idle)
            .field("use_tls", &self.use_tls)
            .finish()
    }
}

impl ImapOtpConfig {
    pub fn validate(&self) -> Result<(), ImapError> {
        let host = self.host.trim();
        if host.is_empty() || host.contains(['\r', '\n', ' ']) {
            return Err(ImapError::InvalidConfig("host must be a valid hostname or IP".into()));
        }
        if self.port == 0 {
            return Err(ImapError::InvalidConfig("port must be non-zero".into()));
        }
        if self.username.trim().is_empty() || self.username.contains(['\r', '\n']) {
            return Err(ImapError::InvalidConfig("username must be non-empty without newlines".into()));
        }
        if self.password.is_empty() || self.password.contains(['\r', '\n']) {
            return Err(ImapError::InvalidConfig("password must be non-empty without newlines".into()));
        }
        let mailbox = self.mailbox.trim();
        if mailbox.is_empty() || mailbox.contains(['\r', '\n']) {
            return Err(ImapError::InvalidConfig("mailbox must be non-empty without newlines".into()));
        }
        if !self.use_tls && !is_loopback_host(host) {
            return Err(ImapError::InvalidConfig(
                "plaintext IMAP is only permitted for loopback hosts (enable use_tls for remote servers)".into(),
            ));
        }
        Ok(())
    }

    pub fn effective_poll_interval(&self) -> Duration {
        Duration::from_secs(self.poll_interval_secs.clamp(5, 300))
    }
}

fn is_loopback_host(host: &str) -> bool {
    let h = host.trim().trim_matches(['[', ']']);
    h.eq_ignore_ascii_case("localhost") || h == "127.0.0.1" || h == "::1"
}

/// Diagnostic result returned by [`test_imap_connection`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImapTestResult {
    pub ok: bool,
    pub mailbox: String,
    pub unseen_count: usize,
    pub supports_idle: bool,
    pub server_greeting: String,
}

/// Running handle for the background IMAP OTP watcher. Dropping or calling [`Self::stop`] terminates it.
pub struct ImapOtpWatcherHandle {
    stop_tx: watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
}

impl ImapOtpWatcherHandle {
    pub fn stop(&mut self) {
        let _ = self.stop_tx.send(true);
        if let Some(handle) = self.task.take() {
            handle.abort();
        }
    }
}

impl Drop for ImapOtpWatcherHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

enum ImapTransport {
    Tls(Box<tokio_rustls::client::TlsStream<TcpStream>>),
    Plain(TcpStream),
}

impl AsyncRead for ImapTransport {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            Self::Tls(s) => std::pin::Pin::new(s.as_mut()).poll_read(cx, buf),
            Self::Plain(s) => std::pin::Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for ImapTransport {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match &mut *self {
            Self::Tls(s) => std::pin::Pin::new(s.as_mut()).poll_write(cx, buf),
            Self::Plain(s) => std::pin::Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            Self::Tls(s) => std::pin::Pin::new(s.as_mut()).poll_flush(cx),
            Self::Plain(s) => std::pin::Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            Self::Tls(s) => std::pin::Pin::new(s.as_mut()).poll_shutdown(cx),
            Self::Plain(s) => std::pin::Pin::new(s).poll_shutdown(cx),
        }
    }
}

#[allow(deprecated)]
fn build_tls_connector() -> Result<TlsConnector, ImapError> {
    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let tls_cfg = ClientConfig::builder_with_provider(Arc::new(default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| ImapError::Tls(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(tls_cfg)))
}

async fn connect_transport(config: &ImapOtpConfig) -> Result<ImapTransport, ImapError> {
    config.validate()?;
    let addr = format!("{}:{}", config.host.trim(), config.port);
    let tcp = tokio::time::timeout(IMAP_CONNECT_TIMEOUT, TcpStream::connect(&addr))
        .await
        .map_err(|_| ImapError::Timeout)?
        .map_err(|e| ImapError::Connection(e.to_string()))?;

    if config.use_tls {
        let connector = build_tls_connector()?;
        let server_name = ServerName::try_from(config.host.trim().to_string())
            .map_err(|e| ImapError::Tls(format!("invalid TLS server name: {e}")))?;
        let tls = tokio::time::timeout(IMAP_CONNECT_TIMEOUT, connector.connect(server_name, tcp))
            .await
            .map_err(|_| ImapError::Timeout)?
            .map_err(|e| ImapError::Tls(e.to_string()))?;
        Ok(ImapTransport::Tls(Box::new(tls)))
    } else {
        Ok(ImapTransport::Plain(tcp))
    }
}

fn quote_imap_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str(r"\\"),
            '"' => out.push_str(r#"\""#),
            '\r' | '\n' => {}
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

#[derive(Debug)]
struct ImapResponseItem {
    line: String,
    literals: Vec<Vec<u8>>,
}

struct ImapSession<S: AsyncRead + AsyncWrite + Unpin> {
    reader: BufReader<S>,
    tag_seq: u32,
}

impl<S: AsyncRead + AsyncWrite + Unpin> ImapSession<S> {
    fn new(stream: S) -> Self {
        Self {
            reader: BufReader::new(stream),
            tag_seq: 0,
        }
    }

    fn next_tag(&mut self) -> String {
        self.tag_seq = self.tag_seq.wrapping_add(1);
        format!("U{:04}", self.tag_seq)
    }

    async fn write_raw(&mut self, data: &str) -> Result<(), ImapError> {
        tokio::time::timeout(IMAP_CMD_TIMEOUT, async {
            self.reader.get_mut().write_all(data.as_bytes()).await?;
            self.reader.get_mut().flush().await?;
            Ok::<(), std::io::Error>(())
        })
        .await
        .map_err(|_| ImapError::Timeout)?
        .map_err(ImapError::Io)
    }

    async fn read_line_bounded(&mut self, timeout: Duration) -> Result<String, ImapError> {
        let mut buf = Vec::new();
        let n = tokio::time::timeout(timeout, async {
            let mut total = 0usize;
            loop {
                let mut byte = [0u8; 1];
                let read = self.reader.read(&mut byte).await?;
                if read == 0 {
                    return Ok::<usize, std::io::Error>(total);
                }
                total += 1;
                if total > MAX_IMAP_LINE_BYTES {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "IMAP line exceeds limit",
                    ));
                }
                buf.push(byte[0]);
                if byte[0] == b'\n' {
                    return Ok(total);
                }
            }
        })
        .await
        .map_err(|_| ImapError::Timeout)?
        .map_err(ImapError::Io)?;

        if n == 0 {
            return Err(ImapError::Connection("IMAP server closed connection".into()));
        }
        Ok(String::from_utf8_lossy(&buf)
            .trim_end_matches(['\r', '\n'])
            .to_string())
    }

    /// Reads one logical IMAP response entry, consuming any RFC 3501 `{N}\r\n<N bytes>` literals.
    async fn read_item(&mut self, timeout: Duration) -> Result<ImapResponseItem, ImapError> {
        let mut line = self.read_line_bounded(timeout).await?;
        let mut literals = Vec::new();

        while let Some(lit_len) = parse_trailing_literal_len(&line) {
            if lit_len > MAX_IMAP_LITERAL_BYTES {
                return Err(ImapError::Protocol(format!(
                    "IMAP literal size {lit_len} exceeds cap"
                )));
            }
            let mut literal = vec![0u8; lit_len];
            tokio::time::timeout(timeout, self.reader.read_exact(&mut literal))
                .await
                .map_err(|_| ImapError::Timeout)?
                .map_err(ImapError::Io)?;
            literals.push(literal);

            let continuation = self.read_line_bounded(timeout).await?;
            line.push(' ');
            line.push_str(&continuation);
        }

        Ok(ImapResponseItem { line, literals })
    }

    async fn read_greeting(&mut self) -> Result<String, ImapError> {
        let item = self.read_item(IMAP_CMD_TIMEOUT).await?;
        if !item.line.starts_with("* OK") && !item.line.starts_with("* PREAUTH") {
            return Err(ImapError::Protocol(format!(
                "unexpected IMAP greeting: {}",
                item.line
            )));
        }
        Ok(item.line)
    }

    async fn command(&mut self, cmd: &str) -> Result<(String, Vec<ImapResponseItem>), ImapError> {
        let tag = self.next_tag();
        let wire = zeroize::Zeroizing::new(format!("{tag} {cmd}\r\n"));
        self.write_raw(&wire).await?;
        let mut untagged = Vec::new();
        let ok_prefix = format!("{tag} OK");
        let no_prefix = format!("{tag} NO");
        let bad_prefix = format!("{tag} BAD");

        for _ in 0..MAX_IMAP_RESPONSE_LINES {
            let item = self.read_item(IMAP_CMD_TIMEOUT).await?;
            if item.line.starts_with(&ok_prefix) {
                return Ok((item.line, untagged));
            }
            if item.line.starts_with(&no_prefix) || item.line.starts_with(&bad_prefix) {
                return Err(ImapError::Protocol(item.line));
            }
            untagged.push(item);
        }
        Err(ImapError::Protocol("IMAP response exceeded line limit".into()))
    }

    async fn capability(&mut self) -> Result<bool, ImapError> {
        let (_, lines) = self.command("CAPABILITY").await?;
        let supports_idle = lines.iter().any(|item| {
            item.line
                .to_ascii_uppercase()
                .split_whitespace()
                .any(|tok| tok == "IDLE")
        });
        Ok(supports_idle)
    }

    async fn login(&mut self, username: &str, password: &str) -> Result<(), ImapError> {
        let quoted = zeroize::Zeroizing::new(quote_imap_string(password));
        let cmd = zeroize::Zeroizing::new(format!(
            "LOGIN {} {}",
            quote_imap_string(username),
            quoted.as_str()
        ));
        self.command(&cmd)
            .await
            .map(|_| ())
            .map_err(|e| ImapError::Auth(e.to_string()))
    }

    async fn select(&mut self, mailbox: &str) -> Result<(), ImapError> {
        let cmd = format!("SELECT {}", quote_imap_string(mailbox));
        self.command(&cmd).await.map(|_| ())
    }

    async fn uid_search_unseen(&mut self) -> Result<Vec<u32>, ImapError> {
        let (_, lines) = self.command("UID SEARCH UNSEEN").await?;
        let mut uids = Vec::new();
        for item in lines {
            let upper = item.line.to_ascii_uppercase();
            if let Some(rest) = upper.strip_prefix("* SEARCH") {
                for tok in rest.split_whitespace() {
                    if let Ok(uid) = tok.parse::<u32>() {
                        uids.push(uid);
                    }
                }
            }
        }
        uids.sort_unstable();
        uids.dedup();
        Ok(uids)
    }

    /// Fetches message headers and a bounded text prefix strictly via `BODY.PEEK` so `\Seen` is never set.
    async fn uid_fetch_peek(&mut self, uid: u32) -> Result<Option<OtpCaptureInput>, ImapError> {
        let cmd = format!(
            "UID FETCH {uid} (BODY.PEEK[HEADER.FIELDS (FROM SUBJECT DATE)] BODY.PEEK[TEXT]<0.8192>)"
        );
        let (_, lines) = self.command(&cmd).await?;
        if lines.is_empty() {
            return Ok(None);
        }

        let mut raw_headers = String::new();
        let mut raw_body = String::new();

        for item in &lines {
            if item.literals.len() >= 2 {
                raw_headers.push_str(&String::from_utf8_lossy(&item.literals[0]));
                raw_body.push_str(&String::from_utf8_lossy(&item.literals[1]));
            } else if item.literals.len() == 1 {
                let lit = String::from_utf8_lossy(&item.literals[0]);
                if item.line.to_ascii_uppercase().contains("HEADER.FIELDS") {
                    raw_headers.push_str(&lit);
                } else {
                    raw_body.push_str(&lit);
                }
            }
        }

        let (from, subject) = parse_email_headers(&raw_headers);
        let decoded_body = decode_email_body(&raw_body);
        if decoded_body.trim().is_empty() && subject.as_deref().unwrap_or("").trim().is_empty() {
            return Ok(None);
        }

        Ok(Some(OtpCaptureInput {
            raw_text: decoded_body,
            title: subject,
            sender: from,
            app_id: None,
            app_name: Some("Email (IMAP)".to_string()),
            channel: OtpChannel::Imap,
            received_at_ms: now_unix_ms(),
        }))
    }

    async fn idle_wait(
        &mut self,
        wait_duration: Duration,
        stop_rx: &mut watch::Receiver<bool>,
    ) -> Result<(), ImapError> {
        let tag = self.next_tag();
        self.write_raw(&format!("{tag} IDLE\r\n")).await?;
        let cont = self.read_line_bounded(IMAP_CMD_TIMEOUT).await?;
        if !cont.starts_with('+') {
            return Err(ImapError::Protocol(format!("IMAP IDLE rejected: {cont}")));
        }

        // Wait for server untagged update, timeout, or stop signal
        let sleep = tokio::time::sleep(wait_duration);
        tokio::pin!(sleep);
        loop {
            let mut line_buf = String::new();
            tokio::select! {
                _ = stop_rx.changed() => {
                    if *stop_rx.borrow() {
                        break;
                    }
                }
                _ = &mut sleep => {
                    break;
                }
                res = self.reader.read_line(&mut line_buf) => {
                    let n = res.map_err(ImapError::Io)?;
                    if n == 0 {
                        return Err(ImapError::Connection("IMAP closed during IDLE".into()));
                    }
                    let upper = line_buf.to_ascii_uppercase();
                    if upper.contains("EXISTS") || upper.contains("RECENT") {
                        break;
                    }
                }
            }
        }

        self.write_raw("DONE\r\n").await?;
        let ok_prefix = format!("{tag} OK");
        for _ in 0..32 {
            let item = self.read_item(IMAP_CMD_TIMEOUT).await?;
            if item.line.starts_with(&ok_prefix) {
                return Ok(());
            }
        }
        Ok(())
    }

    async fn logout(&mut self) {
        let _ = self.command("LOGOUT").await;
    }
}

fn parse_trailing_literal_len(line: &str) -> Option<usize> {
    let trimmed = line.trim_end();
    if !trimmed.ends_with('}') {
        return None;
    }
    let open = trimmed.rfind('{')?;
    let num_str = &trimmed[open + 1..trimmed.len() - 1];
    let num_str = num_str.strip_suffix('+').unwrap_or(num_str);
    num_str.parse::<usize>().ok()
}

fn parse_email_headers(headers: &str) -> (Option<String>, Option<String>) {
    let mut from: Option<String> = None;
    let mut subject: Option<String> = None;
    let mut current_key: Option<&str> = None;

    for line in headers.lines() {
        if line.starts_with(' ') || line.starts_with('\t') {
            // Folded RFC 5322 continuation header line
            let cont = line.trim();
            if !cont.is_empty() {
                match current_key {
                    Some("from") => {
                        if let Some(ref mut f) = from {
                            f.push(' ');
                            f.push_str(cont);
                        }
                    }
                    Some("subject") => {
                        if let Some(ref mut s) = subject {
                            s.push(' ');
                            s.push_str(cont);
                        }
                    }
                    _ => {}
                }
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if key == "from" && !val.is_empty() {
                from = Some(val.to_string());
                current_key = Some("from");
            } else if key == "subject" && !val.is_empty() {
                subject = Some(val.to_string());
                current_key = Some("subject");
            } else {
                current_key = None;
            }
        }
    }

    (from, subject)
}

fn decode_email_body(raw: &str) -> String {
    let qp = decode_quoted_printable(raw);
    if qp.contains("<html") || qp.contains("<body") || qp.contains("<div") || qp.contains("<span") {
        strip_html_tags(&qp)
    } else {
        qp
    }
}

fn decode_quoted_printable(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'=' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                i += 2;
                continue;
            }
            if i + 2 < bytes.len() && bytes[i + 1] == b'\r' && bytes[i + 2] == b'\n' {
                i += 3;
                continue;
            }
            if i + 2 < bytes.len() {
                if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn strip_html_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => {
                in_tag = false;
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
}

/// Tests connectivity, TLS, login, `SELECT`, `CAPABILITY` (`IDLE`), and `UID SEARCH UNSEEN`
/// without mutating mailbox flags or persisting any email content.
pub async fn test_imap_connection(config: &ImapOtpConfig) -> Result<ImapTestResult, ImapError> {
    let transport = connect_transport(config).await?;
    let mut session = ImapSession::new(transport);
    let greeting = session.read_greeting().await?;
    let supports_idle = session.capability().await.unwrap_or(false);
    session.login(&config.username, &config.password).await?;
    session.select(&config.mailbox).await?;
    let unseen = session.uid_search_unseen().await?;
    session.logout().await;
    Ok(ImapTestResult {
        ok: true,
        mailbox: config.mailbox.clone(),
        unseen_count: unseen.len(),
        supports_idle,
        server_greeting: greeting,
    })
}

/// Performs a single local-only `BODY.PEEK` poll over unseen messages (skipping `seen_uids`).
pub async fn poll_imap_unseen_once(
    config: &ImapOtpConfig,
    seen_uids: &mut HashSet<u32>,
) -> Result<Vec<OtpCaptureInput>, ImapError> {
    let transport = connect_transport(config).await?;
    let mut session = ImapSession::new(transport);
    let _ = session.read_greeting().await?;
    session.login(&config.username, &config.password).await?;
    session.select(&config.mailbox).await?;
    let unseen = session.uid_search_unseen().await?;
    let recent: Vec<u32> = unseen
        .into_iter()
        .rev()
        .take(MAX_UNSEEN_CHECK_PER_POLL)
        .filter(|uid| !seen_uids.contains(uid))
        .collect();

    let mut inputs = Vec::new();
    for uid in recent.into_iter().rev() {
        seen_uids.insert(uid);
        if let Some(input) = session.uid_fetch_peek(uid).await? {
            inputs.push(input);
        }
    }
    session.logout().await;
    Ok(inputs)
}

/// Spawns a local-only background IMAP OTP watcher supporting `IDLE` + periodic fallback polling.
/// Invokes `on_capture` for each fetched unseen message input (caller runs `extract_otp` / `capture_otp`).
pub fn spawn_imap_watcher<F, Fut>(
    config: ImapOtpConfig,
    on_capture: F,
) -> Result<ImapOtpWatcherHandle, ImapError>
where
    F: Fn(OtpCaptureInput) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    struct WatcherConfig(ImapOtpConfig);
    impl Drop for WatcherConfig {
        fn drop(&mut self) {
            zeroize::Zeroize::zeroize(&mut self.0.password);
        }
    }
    let protected = WatcherConfig(config);
    protected.0.validate()?;
    let (stop_tx, mut stop_rx) = watch::channel(false);
    let callback = Arc::new(on_capture);

    let task = tokio::spawn(async move {
        let config = &protected.0;
        let mut seen_uids: HashSet<u32> = HashSet::new();
        let mut seen_order: VecDeque<u32> = VecDeque::new();
        let poll_interval = config.effective_poll_interval();

        while !*stop_rx.borrow() {
            match run_imap_watch_session(
                config,
                &mut seen_uids,
                &mut seen_order,
                poll_interval,
                &mut stop_rx,
                &callback,
            )
            .await
            {
                Ok(()) => {}
                Err(_) => {
                    warn!("IMAP OTP watcher cycle failed, retrying");
                }
            }

            if *stop_rx.borrow() {
                break;
            }
            tokio::select! {
                _ = stop_rx.changed() => {}
                _ = tokio::time::sleep(poll_interval) => {}
            }
        }
        debug!("IMAP OTP watcher stopped cleanly");
    });

    Ok(ImapOtpWatcherHandle {
        stop_tx,
        task: Some(task),
    })
}

async fn run_imap_watch_session<F, Fut>(
    config: &ImapOtpConfig,
    seen_uids: &mut HashSet<u32>,
    seen_order: &mut VecDeque<u32>,
    poll_interval: Duration,
    stop_rx: &mut watch::Receiver<bool>,
    on_capture: &Arc<F>,
) -> Result<(), ImapError>
where
    F: Fn(OtpCaptureInput) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let transport = connect_transport(config).await?;
    let mut session = ImapSession::new(transport);
    let _ = session.read_greeting().await?;
    let supports_idle = session.capability().await.unwrap_or(false);
    session.login(&config.username, &config.password).await?;
    session.select(&config.mailbox).await?;

    loop {
        if *stop_rx.borrow() {
            break;
        }
        let unseen = session.uid_search_unseen().await?;
        let to_fetch: Vec<u32> = unseen
            .into_iter()
            .rev()
            .take(MAX_UNSEEN_CHECK_PER_POLL)
            .filter(|uid| !seen_uids.contains(uid))
            .collect();

        for uid in to_fetch.into_iter().rev() {
            if seen_uids.insert(uid) {
                seen_order.push_back(uid);
                while seen_order.len() > MAX_SEEN_UID_CACHE {
                    if let Some(oldest) = seen_order.pop_front() {
                        seen_uids.remove(&oldest);
                    }
                }
            }
            if let Some(input) = session.uid_fetch_peek(uid).await? {
                on_capture(input).await;
            }
        }

        if *stop_rx.borrow() {
            break;
        }

        if config.use_idle && supports_idle {
            session
                .idle_wait(poll_interval.max(Duration::from_secs(30)), stop_rx)
                .await?;
        } else {
            tokio::select! {
                _ = stop_rx.changed() => break,
                _ = tokio::time::sleep(poll_interval) => {}
            }
        }
    }

    session.logout().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::otp::{extract_otp, OtpConfig};
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::net::TcpListener;

    #[test]
    fn imap_config_debug_redacts_password_and_rejects_remote_plaintext() {
        let cfg = ImapOtpConfig {
            enabled: true,
            host: "imap.example.com".into(),
            port: 993,
            username: "alice@example.com".into(),
            password: "super-secret-app-password".into(),
            use_tls: true,
            ..Default::default()
        };
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("super-secret-app-password"));
        assert!(dbg.contains("<redacted>"));
        assert!(cfg.validate().is_ok());

        let mut insecure = cfg.clone();
        insecure.use_tls = false;
        assert!(insecure.validate().is_err());

        // Loopback plaintext is allowed for local tests / mail bridges
        insecure.host = "127.0.0.1".into();
        assert!(insecure.validate().is_ok());
    }

    #[tokio::test]
    async fn mock_tcp_imap_server_extracts_unseen_otp_using_body_peek_without_setting_seen() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let used_body_peek = Arc::new(AtomicBool::new(false));
        let flipped_seen = Arc::new(AtomicBool::new(false));
        let used_peek_srv = used_body_peek.clone();
        let flipped_seen_srv = flipped_seen.clone();

        let server_task = tokio::spawn(async move {
            for _ in 0..2 {
                let Ok((socket, _)) = listener.accept().await else {
                    break;
                };
                let used_peek = used_peek_srv.clone();
                let flipped = flipped_seen_srv.clone();
                tokio::spawn(async move {
                    let mut reader = BufReader::new(socket);
                    let _ = reader
                        .get_mut()
                        .write_all(b"* OK [CAPABILITY IMAP4rev1 IDLE] Mock UniSync IMAP ready\r\n")
                        .await;
                    let mut line = String::new();
                    loop {
                        line.clear();
                        let Ok(n) = reader.read_line(&mut line).await else {
                            break;
                        };
                        if n == 0 {
                            break;
                        }
                        let trimmed = line.trim();
                        let mut parts = trimmed.splitn(2, ' ');
                        let tag = parts.next().unwrap_or("A0");
                        let cmd = parts.next().unwrap_or("");
                        let upper = cmd.to_ascii_uppercase();

                        if upper.starts_with("CAPABILITY") {
                            let _ = reader
                                .get_mut()
                                .write_all(
                                    format!(
                                        "* CAPABILITY IMAP4rev1 IDLE AUTH=PLAIN\r\n{tag} OK CAPABILITY completed\r\n"
                                    )
                                    .as_bytes(),
                                )
                                .await;
                        } else if upper.starts_with("LOGIN") {
                            if cmd.contains("\"alice@example.com\"")
                                && cmd.contains("\"app-pass-123\"")
                            {
                                let _ = reader
                                    .get_mut()
                                    .write_all(format!("{tag} OK LOGIN completed\r\n").as_bytes())
                                    .await;
                            } else {
                                let _ = reader
                                    .get_mut()
                                    .write_all(format!("{tag} NO invalid credentials\r\n").as_bytes())
                                    .await;
                            }
                        } else if upper.starts_with("SELECT") {
                            let _ = reader
                                .get_mut()
                                .write_all(
                                    format!(
                                        "* 1 EXISTS\r\n* 1 RECENT\r\n{tag} OK [READ-WRITE] SELECT completed\r\n"
                                    )
                                    .as_bytes(),
                                )
                                .await;
                        } else if upper.starts_with("UID SEARCH UNSEEN") {
                            let _ = reader
                                .get_mut()
                                .write_all(
                                    format!("* SEARCH 42\r\n{tag} OK UID SEARCH completed\r\n")
                                        .as_bytes(),
                                )
                                .await;
                        } else if upper.starts_with("UID FETCH 42") {
                            if upper.contains("BODY.PEEK") {
                                used_peek.store(true, Ordering::SeqCst);
                            } else if upper.contains("BODY[") {
                                flipped.store(true, Ordering::SeqCst);
                            }
                            let hdr = "From: GitHub <noreply@github.com>\r\nSubject: [GitHub] Verification code\r\n\r\n";
                            let body = "<html><body><p>Your GitHub verification code is <b>739204</b>. Valid for 10 minutes.</p></body></html>";
                            let resp = format!(
                                "* 1 FETCH (UID 42 BODY[HEADER.FIELDS (FROM SUBJECT DATE)] {{{}}}\r\n{} BODY[TEXT]<0> {{{}}}\r\n{})\r\n{} OK UID FETCH completed\r\n",
                                hdr.len(),
                                hdr,
                                body.len(),
                                body,
                                tag
                            );
                            let _ = reader.get_mut().write_all(resp.as_bytes()).await;
                        } else if upper.starts_with("LOGOUT") {
                            let _ = reader
                                .get_mut()
                                .write_all(
                                    format!("* BYE Mock IMAP closing\r\n{tag} OK LOGOUT completed\r\n")
                                        .as_bytes(),
                                )
                                .await;
                            break;
                        }
                    }
                });
            }
        });

        let cfg = ImapOtpConfig {
            enabled: true,
            host: "127.0.0.1".into(),
            port: addr.port(),
            username: "alice@example.com".into(),
            password: "app-pass-123".into(),
            mailbox: "INBOX".into(),
            poll_interval_secs: 5,
            use_idle: true,
            use_tls: false,
        };

        // 1. Test connection helper
        let diag = test_imap_connection(&cfg).await.expect("test connection");
        assert!(diag.ok);
        assert!(diag.supports_idle);
        assert_eq!(diag.unseen_count, 1);

        // 2. Poll unseen messages via BODY.PEEK and extract OTP locally
        let mut seen = HashSet::new();
        let captured = poll_imap_unseen_once(&cfg, &mut seen)
            .await
            .expect("poll once");
        assert_eq!(captured.len(), 1);
        assert!(used_body_peek.load(Ordering::SeqCst));
        assert!(!flipped_seen.load(Ordering::SeqCst));

        let otp = extract_otp(&captured[0], &OtpConfig::default()).expect("extract IMAP OTP");
        assert_eq!(otp.normalized_code, "739204");
        assert_eq!(otp.otp_info.channel, OtpChannel::Imap);
        assert_eq!(otp.otp_info.service_name.as_deref(), Some("GitHub"));
        assert_eq!(otp.otp_info.domain_hint.as_deref(), Some("github.com"));
        assert_eq!(otp.ttl_secs, 600);

        server_task.abort();
    }
}
