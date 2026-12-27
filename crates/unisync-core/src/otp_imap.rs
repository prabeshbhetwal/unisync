//! Opt-in, local-only IMAP email OTP bridge.
//!
//! Security & privacy invariants:
//! - Disabled by default (strictly opt-in).
//! - Connects directly to the user's IMAP server over TLS, using STARTTLS on port 143.
//!   Plaintext TCP is permitted ONLY to loopback hosts (`127.0.0.1`, `::1`, `localhost`) for
//!   local tests or local mail proxies (e.g. Proton Mail Bridge).
//! - Reads unseen email headers and bounded text previews exclusively via `BODY.PEEK[...]`
//!   so the `\Seen` / unread flag is NEVER flipped in the user's inbox.
//! - Runs `crate::otp::extract_otp` strictly in memory and NEVER persists email bodies to disk.

use crate::clock::now_unix_ms;
use crate::otp::OtpCaptureInput;
use crate::storage::Storage;
use base64::Engine as _;
use mail_parser::MessageParser;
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
const MAX_IMAP_LITERAL_BYTES: usize = 256 * 1024;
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

impl zeroize::Zeroize for ImapOtpConfig {
    fn zeroize(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.password);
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
            return Err(ImapError::InvalidConfig(
                "host must be a valid hostname or IP".into(),
            ));
        }
        if self.port == 0 {
            return Err(ImapError::InvalidConfig("port must be non-zero".into()));
        }
        if self.username.trim().is_empty() || self.username.chars().any(char::is_control) {
            return Err(ImapError::InvalidConfig(
                "username must be non-empty without newlines".into(),
            ));
        }
        if self.password.is_empty() || self.password.chars().any(char::is_control) {
            return Err(ImapError::InvalidConfig(
                "password must be non-empty without newlines".into(),
            ));
        }
        let mailbox = self.mailbox.trim();
        if mailbox.is_empty() || mailbox.chars().any(char::is_control) {
            return Err(ImapError::InvalidConfig(
                "mailbox must be non-empty without newlines".into(),
            ));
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
    status: watch::Receiver<ImapWatcherStatus>,
}

#[derive(Clone, Default)]
pub struct ImapWatcherStatus {
    pub active: bool,
    pub running: bool,
    pub last_error: Option<&'static str>,
    pub last_success_at_ms: Option<u64>,
}

impl ImapOtpWatcherHandle {
    pub fn status(&self) -> ImapWatcherStatus {
        let mut status = self.status.borrow().clone();
        status.active = self.task.as_ref().is_some_and(|task| !task.is_finished());
        if !status.active {
            status.running = false;
        }
        status
    }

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
    let mut roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let native = rustls_native_certs::load_native_certs();
    roots.add_parsable_certificates(native.certs);
    let tls_cfg = ClientConfig::builder_with_provider(Arc::new(default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| ImapError::Tls(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(tls_cfg)))
}

async fn connect_session(
    config: &ImapOtpConfig,
) -> Result<(ImapSession<ImapTransport>, String), ImapError> {
    config.validate()?;
    let host = config.host.trim().trim_matches(['[', ']']);
    let tcp = tokio::time::timeout(
        IMAP_CONNECT_TIMEOUT,
        TcpStream::connect((host, config.port)),
    )
    .await
    .map_err(|_| ImapError::Timeout)?
    .map_err(|e| ImapError::Connection(e.to_string()))?;

    if !config.use_tls {
        if !tcp.peer_addr()?.ip().is_loopback() {
            return Err(ImapError::InvalidConfig(
                "plaintext IMAP requires a loopback connection".into(),
            ));
        }
        let mut session = ImapSession::new(ImapTransport::Plain(tcp));
        let greeting = session.read_greeting().await?;
        return Ok((session, greeting));
    }

    let (tcp, starttls) = if config.port == 143 {
        let mut plain = ImapSession::new(tcp);
        let greeting = plain.read_greeting().await?;
        if !greeting.starts_with("* OK") {
            return Err(ImapError::Tls(
                "STARTTLS requires an unauthenticated connection".into(),
            ));
        }
        plain
            .command("STARTTLS")
            .await
            .map_err(|_| ImapError::Tls("server did not accept STARTTLS".into()))?;
        if !plain.reader.buffer().is_empty() {
            return Err(ImapError::Tls("unexpected data after STARTTLS".into()));
        }
        (plain.reader.into_inner(), Some((greeting, plain.tag_seq)))
    } else {
        (tcp, None)
    };
    let connector = tokio::task::spawn_blocking(build_tls_connector)
        .await
        .map_err(|_| ImapError::Tls("could not load trusted certificates".into()))??;
    let server_name = ServerName::try_from(host.to_string())
        .map_err(|e| ImapError::Tls(format!("invalid TLS server name: {e}")))?;
    let tls = tokio::time::timeout(IMAP_CONNECT_TIMEOUT, connector.connect(server_name, tcp))
        .await
        .map_err(|_| ImapError::Timeout)?
        .map_err(|e| ImapError::Tls(e.to_string()))?;
    let mut session = ImapSession::new(ImapTransport::Tls(Box::new(tls)));
    let greeting = if let Some((greeting, tag_seq)) = starttls {
        session.tag_seq = tag_seq;
        greeting
    } else {
        session.read_greeting().await?
    };
    Ok((session, greeting))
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

    async fn read_line_into(&mut self, buf: &mut Vec<u8>) -> Result<(), ImapError> {
        let remaining = MAX_IMAP_LINE_BYTES.saturating_sub(buf.len()) as u64;
        (&mut self.reader)
            .take(remaining)
            .read_until(b'\n', buf)
            .await?;
        if buf.last() == Some(&b'\n') {
            return Ok(());
        }
        if buf.len() < MAX_IMAP_LINE_BYTES {
            return Err(ImapError::Connection(
                "IMAP server closed connection".into(),
            ));
        }
        Err(ImapError::Protocol("IMAP line exceeds limit".into()))
    }

    async fn read_line_bounded(&mut self, timeout: Duration) -> Result<String, ImapError> {
        let mut buf = Vec::new();
        tokio::time::timeout(timeout, self.read_line_into(&mut buf))
            .await
            .map_err(|_| ImapError::Timeout)??;
        Ok(String::from_utf8_lossy(&buf)
            .trim_end_matches(['\r', '\n'])
            .to_string())
    }

    /// Reads one logical IMAP response entry, consuming any RFC 3501 `{N}\r\n<N bytes>` literals.
    async fn read_item(&mut self, timeout: Duration) -> Result<ImapResponseItem, ImapError> {
        let mut line = self.read_line_bounded(timeout).await?;
        let mut literals = Vec::new();

        while let Some(lit_len) = parse_trailing_literal_len(&line) {
            if lit_len.saturating_add(literals.iter().map(Vec::len).sum()) > MAX_IMAP_LITERAL_BYTES
            {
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
        self.command_with_auth(cmd, false).await
    }

    async fn command_with_auth(
        &mut self,
        cmd: &str,
        authenticating: bool,
    ) -> Result<(String, Vec<ImapResponseItem>), ImapError> {
        let tag = self.next_tag();
        let wire = zeroize::Zeroizing::new(format!("{tag} {cmd}\r\n"));
        self.write_raw(&wire).await?;
        tokio::time::timeout(IMAP_CMD_TIMEOUT, self.read_completion(&tag, authenticating))
            .await
            .map_err(|_| ImapError::Timeout)?
    }

    async fn read_completion(
        &mut self,
        tag: &str,
        authenticating: bool,
    ) -> Result<(String, Vec<ImapResponseItem>), ImapError> {
        let mut untagged = Vec::new();
        let mut bytes = 0usize;
        let ok_prefix = format!("{tag} OK");
        let no_prefix = format!("{tag} NO");
        let bad_prefix = format!("{tag} BAD");

        for _ in 0..MAX_IMAP_RESPONSE_LINES {
            let item = self.read_item(IMAP_CMD_TIMEOUT).await?;
            if item.line.starts_with(&ok_prefix) {
                return Ok((item.line, untagged));
            }
            if item.line.starts_with(&no_prefix) || item.line.starts_with(&bad_prefix) {
                return Err(if authenticating {
                    login_failure(&item.line)
                } else {
                    ImapError::Protocol("server rejected the IMAP command".into())
                });
            }
            bytes += item.line.len() + item.literals.iter().map(Vec::len).sum::<usize>();
            if bytes > 2 * MAX_IMAP_LITERAL_BYTES {
                return Err(ImapError::Protocol(
                    "IMAP response exceeded size limit".into(),
                ));
            }
            untagged.push(item);
        }
        Err(ImapError::Protocol(
            "IMAP response exceeded line limit".into(),
        ))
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
        if !username.is_ascii() || !password.is_ascii() {
            let tag = self.next_tag();
            self.write_raw(&format!("{tag} AUTHENTICATE PLAIN\r\n"))
                .await?;
            let reply = self.read_line_bounded(IMAP_CMD_TIMEOUT).await?;
            if !reply.starts_with('+') {
                return Err(login_failure(&reply));
            }
            let credentials = zeroize::Zeroizing::new(format!("\0{username}\0{password}"));
            let mut response = zeroize::Zeroizing::new(
                base64::engine::general_purpose::STANDARD.encode(credentials.as_bytes()),
            );
            response.push_str("\r\n");
            self.write_raw(&response).await?;
            tokio::time::timeout(IMAP_CMD_TIMEOUT, self.read_completion(&tag, true))
                .await
                .map_err(|_| ImapError::Timeout)??;
            return Ok(());
        }
        let quoted = zeroize::Zeroizing::new(quote_imap_string(password));
        let cmd = zeroize::Zeroizing::new(format!(
            "LOGIN {} {}",
            quote_imap_string(username),
            quoted.as_str()
        ));
        self.command_with_auth(&cmd, true).await.map(|_| ())
    }

    async fn select(&mut self, mailbox: &str) -> Result<Option<u32>, ImapError> {
        let cmd = format!("EXAMINE {}", quote_imap_string(mailbox));
        let (tagged, items) = self.command(&cmd).await?;
        let uid_validity = items
            .iter()
            .map(|item| item.line.as_str())
            .chain([tagged.as_str()])
            .find_map(|line| {
                let (_, value) = line.split_once("[UIDVALIDITY ")?;
                value.split_once(']')?.0.trim().parse().ok()
            });
        Ok(uid_validity)
    }

    async fn uid_search_unseen(&mut self, recent_only: bool) -> Result<Vec<u32>, ImapError> {
        let command = if recent_only {
            // IMAP SINCE compares calendar dates without time zones. Leave room for
            // either date boundary, then apply the exact TTL using INTERNALDATE.
            let since = now_unix_ms().saturating_sub(2 * 24 * 60 * 60 * 1000);
            let date = chrono::DateTime::from_timestamp_millis(since as i64)
                .ok_or(ImapError::Protocol("invalid local clock".into()))?;
            format!("UID SEARCH UNSEEN SINCE {}", date.format("%d-%b-%Y"))
        } else {
            "UID SEARCH UNSEEN".into()
        };
        let (_, lines) = self.command(&command).await?;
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

    /// Fetches a bounded RFC 5322 message without changing its unread flag.
    async fn uid_fetch_peek(&mut self, uid: u32) -> Result<Option<OtpCaptureInput>, ImapError> {
        let cmd =
            format!("UID FETCH {uid} (UID INTERNALDATE BODY.PEEK[]<0.{MAX_IMAP_LITERAL_BYTES}>)");
        let (_, lines) = self.command(&cmd).await?;
        for item in lines {
            let upper = item.line.to_ascii_uppercase();
            let Some(fetched_uid) = upper
                .split_once("UID ")
                .and_then(|(_, value)| value.split_ascii_whitespace().next())
                .and_then(|value| value.trim_end_matches(')').parse::<u32>().ok())
            else {
                continue;
            };
            if fetched_uid != uid || !upper.contains("BODY[]<0>") {
                continue;
            }
            let Some(received_at_ms) = internal_date_ms(&item.line) else {
                continue;
            };
            let now_ms = now_unix_ms();
            if received_at_ms.saturating_add(crate::otp::MAX_OTP_TTL_SECS * 1000) <= now_ms {
                continue;
            }
            if let [raw] = item.literals.as_slice() {
                return Ok(decode_email(raw, received_at_ms.min(now_ms)));
            }
        }
        Ok(None)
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
        let mut line_buf = Vec::new();
        loop {
            tokio::select! {
                _ = stop_rx.changed() => break,
                _ = &mut sleep => {
                    break;
                }
                res = self.read_line_into(&mut line_buf) => {
                    res?;
                    let line = String::from_utf8_lossy(&line_buf).to_ascii_uppercase();
                    line_buf.clear();
                    if line.starts_with("* BYE") {
                        return Err(ImapError::Connection("IMAP closed during IDLE".into()));
                    }
                    if matches!(line.split_ascii_whitespace().nth(2), Some("EXISTS" | "RECENT")) {
                        break;
                    }
                }
            }
        }

        self.write_raw("DONE\r\n").await?;
        let ok_prefix = format!("{tag} OK");
        if !line_buf.is_empty() {
            tokio::time::timeout(IMAP_CMD_TIMEOUT, self.read_line_into(&mut line_buf))
                .await
                .map_err(|_| ImapError::Timeout)??;
        }
        for _ in 0..32 {
            let item = self.read_item(IMAP_CMD_TIMEOUT).await?;
            if item.line.starts_with(&ok_prefix) {
                return Ok(());
            }
        }
        Err(ImapError::Protocol(
            "IMAP server did not complete IDLE".into(),
        ))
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

fn internal_date_ms(line: &str) -> Option<u64> {
    let start = line.to_ascii_uppercase().find(" INTERNALDATE \"")? + " INTERNALDATE \"".len();
    let (date, _) = line.get(start..)?.split_once('"')?;
    let date = chrono::DateTime::parse_from_str(date.trim(), "%e-%b-%Y %T %z").ok()?;
    date.timestamp_millis().try_into().ok()
}

fn decode_email(raw: &[u8], received_at_ms: u64) -> Option<OtpCaptureInput> {
    let message = MessageParser::default().parse(raw)?;
    let truncated = raw.len() >= MAX_IMAP_LITERAL_BYTES;
    if truncated && message.root_part().raw_body_offset() as usize >= raw.len() {
        return None;
    }
    let subject = message.subject().map(str::to_owned);
    let from = message
        .from()
        .and_then(|list| list.first())
        .and_then(|mailbox| {
            mailbox
                .address
                .as_deref()
                .or(mailbox.name.as_deref())
                .map(str::to_owned)
        });
    // Read complete text parts preceding a large attachment, and skip a part
    // that reaches the fetch boundary where its final token may be incomplete.
    let mut text = String::new();
    for index in 0..message.text_body_count() {
        let part = message.text_part(index as u32);
        if part.is_some_and(|part| {
            !part.is_encoding_problem
                && (!truncated || (part.raw_end_offset() as usize) < raw.len())
        }) {
            if let Some(decoded) = message.body_text(index) {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&decoded);
            }
        }
    }
    if text.trim().is_empty() && subject.as_deref().unwrap_or_default().trim().is_empty() {
        return None;
    }
    Some(OtpCaptureInput {
        raw_text: text,
        title: subject,
        sender: from,
        app_id: None,
        app_name: Some("Email (IMAP)".to_string()),
        channel: OtpChannel::Imap,
        received_at_ms,
    })
}

/// Tests authentication and read-only mailbox access without changing unseen messages.
pub async fn test_imap_connection(config: &ImapOtpConfig) -> Result<ImapTestResult, ImapError> {
    let (mut session, greeting) = connect_session(config).await?;
    session.login(&config.username, &config.password).await?;
    let supports_idle = session.capability().await?;
    session.select(&config.mailbox).await?;
    let unseen = session.uid_search_unseen(false).await?;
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
    let (mut session, _) = connect_session(config).await?;
    session.login(&config.username, &config.password).await?;
    session.select(&config.mailbox).await?;
    let unseen = session.uid_search_unseen(true).await?;
    let recent: Vec<u32> = unseen
        .into_iter()
        .rev()
        .take(MAX_UNSEEN_CHECK_PER_POLL)
        .filter(|uid| !seen_uids.contains(uid))
        .collect();

    let mut inputs = Vec::new();
    for &uid in recent.iter().rev() {
        if let Some(input) = session.uid_fetch_peek(uid).await? {
            inputs.push(input);
        }
    }
    seen_uids.extend(recent);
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
    spawn_imap_watcher_with_checkpoint(config, None, move |input| {
        let future = on_capture(input);
        async move {
            future.await;
            true
        }
    })
}

pub(crate) fn spawn_imap_watcher_with_checkpoint<F, Fut>(
    config: ImapOtpConfig,
    checkpoint: Option<ImapCheckpoint>,
    on_capture: F,
) -> Result<ImapOtpWatcherHandle, ImapError>
where
    F: Fn(OtpCaptureInput) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = bool> + Send + 'static,
{
    let config = zeroize::Zeroizing::new(config);
    config.validate()?;
    let (stop_tx, mut stop_rx) = watch::channel(false);
    let (status_tx, status) = watch::channel(ImapWatcherStatus::default());
    let callback = Arc::new(on_capture);

    let task = tokio::spawn(async move {
        let mut seen = checkpoint
            .as_ref()
            .map(ImapCheckpoint::load)
            .unwrap_or_default();
        let poll_interval = config.effective_poll_interval();
        let mut delay = poll_interval;

        while !*stop_rx.borrow() {
            let last_success = status_tx.borrow().last_success_at_ms;
            match run_imap_watch_session(
                &config,
                &mut seen,
                checkpoint.as_ref(),
                &mut stop_rx,
                &status_tx,
                &callback,
            )
            .await
            {
                Ok(()) => break,
                Err(error) => {
                    let message = match &error {
                        ImapError::Auth(_) => "Mail sign-in failed. Check your username and app password, then restart the watcher.",
                        ImapError::InvalidConfig(_) => "Check your mail account settings.",
                        ImapError::Tls(_) => "Mail TLS connection failed. Check the server and certificate.",
                        ImapError::Protocol(_) => "The mail server rejected the request or sent an invalid response.",
                        ImapError::Timeout => "The mail server timed out.",
                        ImapError::Connection(_) | ImapError::Io(_) => "Could not connect to the mail server.",
                    };
                    status_tx.send_modify(|status| {
                        status.running = false;
                        status.last_error = Some(message);
                    });
                    warn!(message, "IMAP OTP watcher failed");
                    if matches!(error, ImapError::Auth(_) | ImapError::InvalidConfig(_)) {
                        break;
                    }
                    if status_tx.borrow().last_success_at_ms != last_success {
                        delay = poll_interval;
                    }
                }
            }

            if *stop_rx.borrow() {
                break;
            }
            tokio::select! {
                _ = stop_rx.changed() => {}
                _ = tokio::time::sleep(delay) => {}
            }
            delay = delay.saturating_mul(2).min(Duration::from_secs(300));
        }
        status_tx.send_modify(|status| status.running = false);
        debug!("IMAP OTP watcher stopped cleanly");
    });

    Ok(ImapOtpWatcherHandle {
        stop_tx,
        task: Some(task),
        status,
    })
}

pub(crate) struct ImapCheckpoint {
    storage: Arc<Storage>,
    key: String,
}

impl ImapCheckpoint {
    pub(crate) fn new(config: &ImapOtpConfig, storage: Arc<Storage>, key: &[u8; 32]) -> Self {
        let mailbox = serde_json::to_vec(&(
            "unisync-imap-mailbox-v1",
            config.host.trim().to_ascii_lowercase(),
            config.port,
            &config.username,
            &config.mailbox,
        ))
        .expect("serialize the IMAP mailbox identifier");
        let hash = blake3::keyed_hash(key, &mailbox);
        Self {
            storage,
            key: format!("imap-seen-v1/{hash}"),
        }
    }

    fn load(&self) -> SeenMessages {
        let mut seen = self
            .storage
            .read_config(&self.key)
            .ok()
            .flatten()
            .filter(|raw| raw.len() < 8192)
            .and_then(|raw| serde_json::from_str::<SeenMessages>(&raw).ok())
            .unwrap_or_default();
        seen.order.truncate(MAX_SEEN_UID_CACHE);
        seen.uids.extend(seen.order.iter().copied());
        seen
    }

    fn save(&self, seen: &SeenMessages) {
        if seen.uid_validity.is_none() {
            return;
        }
        let value = serde_json::to_string(seen).expect("serialize IMAP UID checkpoint");
        if self.storage.write_config(&self.key, &value).is_err() {
            warn!("Could not persist the local mail checkpoint");
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct SeenMessages {
    uid_validity: Option<u32>,
    #[serde(skip)]
    uids: HashSet<u32>,
    order: VecDeque<u32>,
}

async fn run_imap_watch_session<F, Fut>(
    config: &ImapOtpConfig,
    seen: &mut SeenMessages,
    checkpoint: Option<&ImapCheckpoint>,
    stop_rx: &mut watch::Receiver<bool>,
    status_tx: &watch::Sender<ImapWatcherStatus>,
    on_capture: &Arc<F>,
) -> Result<(), ImapError>
where
    F: Fn(OtpCaptureInput) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = bool> + Send + 'static,
{
    let (mut session, _) = connect_session(config).await?;
    session.login(&config.username, &config.password).await?;
    let supports_idle = config.use_idle && session.capability().await?;
    let uid_validity = session.select(&config.mailbox).await?;
    if uid_validity.is_none() || uid_validity != seen.uid_validity {
        *seen = SeenMessages {
            uid_validity,
            ..SeenMessages::default()
        };
    }
    let poll_interval = config.effective_poll_interval();

    loop {
        if *stop_rx.borrow() {
            break;
        }
        let unseen = session.uid_search_unseen(true).await?;
        let to_fetch: Vec<u32> = unseen
            .into_iter()
            .rev()
            .filter(|uid| !seen.uids.contains(uid))
            .take(MAX_UNSEEN_CHECK_PER_POLL)
            .collect();

        for uid in to_fetch.into_iter().rev() {
            if let Some(input) = session.uid_fetch_peek(uid).await? {
                if !on_capture(input).await {
                    continue;
                }
            }
            seen.uids.insert(uid);
            seen.order.push_back(uid);
            if seen.order.len() > MAX_SEEN_UID_CACHE {
                if let Some(oldest) = seen.order.pop_front() {
                    seen.uids.remove(&oldest);
                }
            }
            if let Some(checkpoint) = checkpoint {
                checkpoint.save(seen);
            }
        }
        status_tx.send_modify(|status| {
            status.running = true;
            status.last_error = None;
            status.last_success_at_ms = Some(now_unix_ms());
        });

        if *stop_rx.borrow() {
            break;
        }

        if supports_idle {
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

fn login_failure(reply: &str) -> ImapError {
    let reply = reply.to_ascii_lowercase();
    let status_text = reply.splitn(3, ' ').nth(2).unwrap_or("").trim_start();
    let credential_failure = if let Some(code) = status_text.strip_prefix('[') {
        code.split_once(']').is_some_and(|(code, _)| {
            matches!(
                code,
                "authenticationfailed" | "authorizationfailed" | "expired"
            )
        })
    } else {
        [
            "authentication failed",
            "authenticationfailed",
            "invalid credentials",
            "invalid password",
            "login failed",
            "bad password",
        ]
        .iter()
        .any(|reason| status_text.starts_with(reason))
    };
    if credential_failure {
        ImapError::Auth("check your username and app password".into())
    } else {
        ImapError::Protocol("mail sign-in was refused; retrying may succeed".into())
    }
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
        use base64::Engine as _;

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
                                    .write_all(
                                        format!("{tag} NO invalid credentials\r\n").as_bytes(),
                                    )
                                    .await;
                            }
                        } else if upper.starts_with("EXAMINE") {
                            let _ = reader
                                .get_mut()
                                .write_all(
                                    format!(
                                        "* 2 EXISTS\r\n* OK [UIDVALIDITY 123]\r\n{tag} OK [READ-ONLY] EXAMINE completed\r\n"
                                    )
                                    .as_bytes(),
                                )
                                .await;
                        } else if upper.starts_with("UID SEARCH UNSEEN") {
                            let _ = reader
                                .get_mut()
                                .write_all(
                                    format!("* SEARCH 41 42\r\n{tag} OK UID SEARCH completed\r\n")
                                        .as_bytes(),
                                )
                                .await;
                        } else if let Some(uid) = upper
                            .strip_prefix("UID FETCH ")
                            .and_then(|rest| rest.split_ascii_whitespace().next())
                        {
                            if upper.contains("BODY.PEEK") {
                                used_peek.store(true, Ordering::SeqCst);
                            } else if upper.contains("BODY[") {
                                flipped.store(true, Ordering::SeqCst);
                            }
                            let body = base64::engine::general_purpose::STANDARD.encode("<html><head><style>.x { color: #476183; }</style></head><body><p>Your GitHub verification code is <b>739204</b>. Valid for 10 minutes.</p></body></html>");
                            let message = format!("From: =?UTF-8?B?R2l0SHVi?= <noreply@github.com>\r\nSubject: =?UTF-8?Q?GitHub_verification_code?=\r\nMIME-Version: 1.0\r\nContent-Type: multipart/alternative; boundary=parts\r\n\r\n--parts\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{body}\r\n--parts--\r\n");
                            let seconds =
                                now_unix_ms() as i64 / 1000 - if uid == "41" { 7200 } else { 30 };
                            let date = chrono::DateTime::from_timestamp(seconds, 0)
                                .unwrap()
                                .format("%e-%b-%Y %T %z");
                            let resp = format!(
                                "* 1 FETCH (UID {uid} INTERNALDATE \"{date}\" BODY[]<0> {{{}}}\r\n{message})\r\n{tag} OK UID FETCH completed\r\n",
                                message.len(),
                            );
                            let _ = reader.get_mut().write_all(resp.as_bytes()).await;
                        } else if upper.starts_with("LOGOUT") {
                            let _ = reader
                                .get_mut()
                                .write_all(
                                    format!(
                                        "* BYE Mock IMAP closing\r\n{tag} OK LOGOUT completed\r\n"
                                    )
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
        assert_eq!(diag.unseen_count, 2);

        // 2. Poll unseen messages via BODY.PEEK and extract OTP locally
        let mut seen = HashSet::new();
        let captured = poll_imap_unseen_once(&cfg, &mut seen)
            .await
            .expect("poll once");
        assert_eq!(captured.len(), 1);
        assert!(!captured[0].raw_text.contains("476183"));
        assert_eq!(
            captured[0].title.as_deref(),
            Some("GitHub verification code")
        );
        assert!(captured[0].received_at_ms <= now_unix_ms() - 30_000);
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

    #[tokio::test]
    async fn auth_rejection_stops_the_watcher_and_preserves_a_safe_error() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            socket
                .get_mut()
                .write_all(b"* OK Mock mail server ready\r\n")
                .await
                .unwrap();
            let mut line = String::new();
            socket.read_line(&mut line).await.unwrap();
            let tag = line.split_ascii_whitespace().next().unwrap();
            socket
                .get_mut()
                .write_all(
                    format!("{tag} NO [AUTHENTICATIONFAILED] Rejected synthetic-password\r\n")
                        .as_bytes(),
                )
                .await
                .unwrap();
        });
        let watcher = spawn_imap_watcher(
            ImapOtpConfig {
                host: "127.0.0.1".into(),
                port,
                username: "mail@example.com".into(),
                password: "synthetic-password".into(),
                use_tls: false,
                ..Default::default()
            },
            |_| async { panic!("unexpected capture") },
        )
        .unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !watcher.task.as_ref().unwrap().is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        server.await.unwrap();
        let status = watcher.status();
        assert!(!status.running);
        assert!(status.last_error.unwrap().contains("app password"));
        assert!(!status.last_error.unwrap().contains("synthetic-password"));
    }

    #[tokio::test]
    async fn temporary_login_refusal_is_retryable() {
        for hint in ["UNAVAILABLE", "INUSE", "SERVERBUG"] {
            let (client, mut server) = tokio::io::duplex(2048);
            let mut session = ImapSession::new(client);
            server
                .write_all(format!("A001 NO [{hint}] try later\r\n").as_bytes())
                .await
                .unwrap();
            assert!(matches!(
                session.read_completion("A001", true).await,
                Err(ImapError::Protocol(_))
            ));
        }
        assert!(matches!(
            login_failure("A001 NO Invalid credentials"),
            ImapError::Auth(_)
        ));
    }

    #[tokio::test]
    async fn idle_timeout_preserves_a_partial_line_until_done_is_acknowledged() {
        let (client, server) = tokio::io::duplex(2048);
        let mut session = ImapSession::new(client);
        let server = tokio::spawn(async move {
            let mut server = BufReader::new(server);
            let mut line = String::new();
            server.read_line(&mut line).await.unwrap();
            let tag = line.split_ascii_whitespace().next().unwrap().to_owned();
            assert!(line.ends_with(" IDLE\r\n"));
            server
                .get_mut()
                .write_all(b"+ idling\r\n* 1 EXI")
                .await
                .unwrap();
            line.clear();
            server.read_line(&mut line).await.unwrap();
            assert_eq!(line, "DONE\r\n");
            server
                .get_mut()
                .write_all(format!("STS\r\n{tag} OK IDLE completed\r\n").as_bytes())
                .await
                .unwrap();
        });
        let (_tx, mut rx) = watch::channel(false);
        session
            .idle_wait(Duration::from_millis(20), &mut rx)
            .await
            .unwrap();
        server.await.unwrap();
    }

    #[test]
    fn checkpoint_survives_reopening_and_is_scoped_to_the_mailbox() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Arc::new(Storage::open(dir.path().join("history.db"), &[1; 32]).unwrap());
        let mut config = ImapOtpConfig {
            host: "imap.example.com".into(),
            username: "mail@example.com".into(),
            ..Default::default()
        };
        let checkpoint = ImapCheckpoint::new(&config, storage.clone(), &[2; 32]);
        checkpoint.save(&SeenMessages {
            uid_validity: Some(123),
            order: VecDeque::from([42]),
            ..Default::default()
        });
        drop(checkpoint);
        let reopened = ImapCheckpoint::new(&config, storage.clone(), &[2; 32]).load();
        assert_eq!(reopened.uid_validity, Some(123));
        assert!(reopened.uids.contains(&42));
        config.mailbox = "Archive".into();
        assert!(ImapCheckpoint::new(&config, storage, &[2; 32])
            .load()
            .uids
            .is_empty());
    }
}
