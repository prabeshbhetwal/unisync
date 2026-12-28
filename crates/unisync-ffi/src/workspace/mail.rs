//! Mobile IMAP has no plaintext preference file. Only the native vault can
//! supply a previously opted-in account. Never echo a request or server text.

use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};
use unisync_core::{test_imap_connection, ImapError, ImapOtpConfig, ImapTestResult, UniSyncEngine};
use zeroize::{Zeroize, Zeroizing};

const INVALID: &str = "Check the IMAP server, port, username, app password and mailbox.";

// Extract before deserializing. Even a malformed request or a policy rejection
// now drops the password through Zeroizing, without duplicating the string.
struct MailRequest {
    fields: Value,
    password: Zeroizing<String>,
}

impl From<Value> for MailRequest {
    fn from(mut fields: Value) -> Self {
        let password = match fields.get_mut("password") {
            Some(Value::String(value)) => std::mem::take(value),
            _ => String::new(),
        };
        Self {
            fields,
            password: Zeroizing::new(password),
        }
    }
}

#[derive(Debug)]
struct CheckedAccount(ImapOtpConfig);

impl Drop for CheckedAccount {
    fn drop(&mut self) {
        self.0.password.zeroize();
    }
}

fn valid_host(host: &str) -> bool {
    // Support explicit TLS endpoints on private networks and local proxies.
    // Never accept a URL, an empty DNS label, or a link-local IPv4 target.
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        return !ip.is_link_local()
            && !ip.is_unspecified()
            && !ip.is_multicast()
            && !ip.is_broadcast();
    }
    host.len() <= 253
        && !host.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn config(
    args: impl Into<MailRequest>,
    device: &str,
    start: bool,
) -> Result<CheckedAccount, String> {
    let MailRequest {
        fields,
        mut password,
    } = args.into();
    if fields["device_id"].as_str() != Some(device) {
        return Err("The saved account belongs to a different device profile.".into());
    }
    let mut checked = CheckedAccount(serde_json::from_value(fields).map_err(|_| INVALID)?);
    let cfg = &mut checked.0;
    cfg.password = std::mem::take(&mut *password);
    if !cfg.use_tls
        || (start && !cfg.enabled)
        || !valid_host(&cfg.host)
        || [&cfg.username, &cfg.password, &cfg.mailbox]
            .iter()
            .any(|s| s.len() > 1024 || s.chars().any(char::is_control))
        || cfg.validate().is_err()
    {
        return Err(INVALID.into());
    }
    Ok(checked)
}

struct MailScope {
    work_safe: bool,
    work_only: bool,
}

impl MailScope {
    fn current(engine: &UniSyncEngine) -> Self {
        let spaces = engine.get_spaces_state();
        Self {
            work_safe: spaces.enabled && spaces.work_safe,
            work_only: engine.local_allowed_spaces() & unisync_protocol::SPACE_MASK_PERSONAL == 0,
        }
    }

    fn paused(&self) -> bool {
        self.work_safe || self.work_only
    }
}

fn state(engine: &UniSyncEngine) -> Value {
    let scope = MailScope::current(engine);
    let enabled = engine.otp_config().enabled;
    if scope.paused() || !enabled {
        engine.stop_imap_watcher();
    }
    let watcher = engine.imap_watcher_status();
    json!({
        "device_id": engine.device_id().to_hex(),
        "otp_enabled": enabled,
        "running": watcher.running,
        "connecting": watcher.active && !watcher.running && watcher.last_error.is_none(),
        "last_error": watcher.last_error,
        "last_success_at_ms": watcher.last_success_at_ms,
        "work_safe": scope.work_safe,
        "work_only": scope.work_only,
    })
}

fn diagnostic(result: Result<ImapTestResult, ImapError>) -> Value {
    // An IMAP server can include arbitrary text (even credentials) in
    // greetings and negative responses. Return only known fields.
    let issue = match result {
        Ok(info) if info.ok => {
            return json!({"verified": true, "supports_idle": info.supports_idle,
                          "unseen_count": info.unseen_count});
        }
        Err(ImapError::Auth(_)) => {
            "Sign-in failed. Check your username and app password, and make sure IMAP is enabled."
        }
        Err(ImapError::Tls(_)) => {
            "TLS verification failed. Check the server name and secure IMAP port."
        }
        Err(ImapError::Timeout) => {
            "The server took too long to respond. Check your connection and try again."
        }
        Err(ImapError::Connection(_) | ImapError::Io(_)) => {
            "Couldn’t reach the IMAP server. Check your network, host and port."
        }
        Err(ImapError::Protocol(_)) => {
            "Couldn’t open this mailbox. Check the folder name and IMAP settings."
        }
        _ => INVALID,
    };
    json!({"verified": false, "issue": issue})
}

pub(crate) async fn handle(
    engine: Arc<UniSyncEngine>,
    op: &str,
    args: Value,
) -> Result<Value, String> {
    let args = MailRequest::from(args);
    let device = engine.device_id().to_hex();
    match op {
        "state" => {}
        "test" => {
            let paused = || json!({"verified": false, "issue": "Email codes require access to Personal Space."});
            if MailScope::current(&engine).paused() {
                engine.stop_imap_watcher();
                return Ok(paused());
            }
            let cfg = match config(args, &device, false) {
                Ok(cfg) => cfg,
                Err(issue) => return Ok(json!({"verified": false, "issue": issue})),
            };
            let result =
                tokio::time::timeout(Duration::from_secs(30), test_imap_connection(&cfg.0))
                    .await
                    .unwrap_or(Err(ImapError::Timeout));
            if MailScope::current(&engine).paused() {
                engine.stop_imap_watcher();
                return Ok(paused());
            }
            return Ok(diagnostic(result));
        }
        "start" | "resume" => {
            if engine.otp_config().enabled && !MailScope::current(&engine).paused() {
                let mut account = config(args, &device, true)?;
                // Keep the seen-UID cache when the same watcher is already active.
                if op == "start" || !engine.has_imap_watcher() {
                    engine
                        .start_imap_watcher(std::mem::take(&mut account.0))
                        .map_err(|_| INVALID)?;
                }
            }
        }
        "stop" => engine.stop_imap_watcher(),
        _ => return Err("Unknown mail operation.".into()),
    }
    // Recheck after starting, as scope and the master OTP switch may change.
    Ok(state(&engine))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Value {
        json!({"host": "imap.example.invalid", "username": "test", "password": "synthetic secret",
               "device_id": "demo", "enabled": true})
    }

    #[test]
    fn watch_requires_opt_in_matching_profile_and_tls_even_on_loopback() {
        let cfg = config(sample(), "demo", true).unwrap();
        assert!(cfg.0.use_tls && cfg.0.use_idle);
        assert_eq!((cfg.0.port, cfg.0.mailbox.as_str()), (993, "INBOX"));
        assert!(config(sample(), "other", true).is_err());
        let mut request = sample();
        request["enabled"] = json!(false);
        assert!(config(request.clone(), "demo", true).is_err());
        assert!(config(request.clone(), "demo", false).is_ok());
        request["host"] = json!("127.0.0.1");
        request["use_tls"] = json!(false);
        assert!(config(request, "demo", false).is_err());
    }

    #[test]
    fn rejects_malformed_labels_and_link_local_addresses() {
        for host in [
            "",
            ".imap.test",
            "imap..test",
            "imap.test.",
            "-bad.test",
            "bad-.test",
            "169.254.169.254",
            "999.1.2.3",
            "0.0.0.0",
        ] {
            assert!(!valid_host(host));
        }
        assert!(!valid_host(&format!("{}.test", "a".repeat(64))));
        assert!(valid_host("imap-1.example.invalid"));
        assert!(valid_host("192.168.1.20"));
    }

    #[test]
    fn credential_moves_out_before_profile_or_input_validation() {
        let request = MailRequest::from(sample());
        assert_eq!(request.fields["password"], "");
        assert!(!request.password.is_empty());
        assert!(config(request, "unrelated", true).is_err());
    }

    #[test]
    fn rejects_malformed_settings_without_echoing_input() {
        for (key, value) in [
            ("port", json!(0)),
            ("port", json!(65536)),
            ("port", json!("synthetic secret")),
            ("host", json!("https://imap.example.invalid")),
            ("mailbox", json!("INBOX\r\nLOGOUT")),
            ("password", json!("")),
            ("username", json!("test\u{0}user")),
        ] {
            let mut request = sample();
            request[key] = value;
            assert_eq!(config(request, "demo", true).unwrap_err(), INVALID);
        }
    }

    #[test]
    fn diagnostics_exclude_server_messages_and_mailbox() {
        let response = diagnostic(Ok(ImapTestResult {
            ok: true,
            supports_idle: true,
            unseen_count: 2,
            mailbox: "sensitive folder".into(),
            server_greeting: "synthetic secret".into(),
        }));
        assert_eq!(
            response,
            json!({"verified": true, "supports_idle": true, "unseen_count": 2})
        );
        for error in [
            ImapError::Auth("synthetic secret".into()),
            ImapError::Protocol("synthetic secret".into()),
            ImapError::Tls("synthetic secret".into()),
        ] {
            let failure = diagnostic(Err(error));
            assert_eq!(failure["verified"], false);
            assert!(!failure.to_string().contains("synthetic secret"));
        }
    }

    #[tokio::test]
    async fn watcher_respects_global_otp_switch_and_explicit_stop() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = unisync_core::EngineConfig::default_for(
            dir.path().to_owned(),
            "Mail test".into(),
            unisync_protocol::PlatformKind::Ios,
        );
        cfg.bind_addr = "127.0.0.1:0".parse().unwrap();
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        cfg.enable_clipboard_download_worker = false;
        let engine = UniSyncEngine::start(cfg).await.unwrap();
        let state = handle(engine.clone(), "state", json!({})).await.unwrap();
        assert_eq!(state["running"], false);
        assert_eq!(state["connecting"], false);

        // Only a local TLS socket is reachable. No login or clipboard access.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut account = sample();
        account["host"] = json!("127.0.0.1");
        account["port"] = json!(listener.local_addr().unwrap().port());
        account["device_id"] = state["device_id"].clone();
        let request = |op: &'static str| handle(engine.clone(), op, account.clone());
        let started = request("start").await.unwrap();
        assert_eq!(started["running"], false);
        assert_eq!(started["connecting"], true);
        assert!(!started.to_string().contains("synthetic secret"));
        let mut master = engine.otp_config();
        master.enabled = false;
        engine.set_otp_config(master.clone()).unwrap();
        assert!(!engine.imap_watcher_running());
        assert_eq!(request("resume").await.unwrap()["connecting"], false);
        master.enabled = true;
        engine.set_otp_config(master).unwrap();
        assert_eq!(request("resume").await.unwrap()["connecting"], true);
        engine.set_work_safe(true).unwrap();
        for op in ["state", "start", "resume"] {
            let paused = request(op).await.unwrap();
            assert_eq!(paused["work_safe"], true);
            assert_eq!(paused["running"], false);
            assert_eq!(paused["connecting"], false);
        }
        assert_eq!(request("test").await.unwrap()["verified"], false);
        engine.set_work_safe(false).unwrap();
        assert_eq!(request("resume").await.unwrap()["connecting"], true);
        let stopped = request("stop").await.unwrap();
        assert_eq!(stopped["running"], false);
        assert_eq!(stopped["connecting"], false);
        engine
            .set_device_space_role(engine.device_id(), unisync_core::DeviceSpaceRole::Work)
            .await
            .unwrap();
        let blocked = request("resume").await.unwrap();
        assert_eq!(blocked["work_only"], true);
        assert_eq!(blocked["running"], false);
        assert_eq!(blocked["connecting"], false);
        assert_eq!(request("test").await.unwrap()["verified"], false);
        engine.shutdown();
    }
}
