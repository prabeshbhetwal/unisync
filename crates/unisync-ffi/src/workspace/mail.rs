//! Mobile IMAP has no plaintext preference file. Only the native vault can
//! supply a previously opted-in account. Never echo a request or server text.

use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};
use unisync_core::{test_imap_connection, ImapError, ImapOtpConfig, ImapTestResult, UniSyncEngine};
use zeroize::Zeroize;

const INVALID: &str = "Check the IMAP server, port, username, app password and mailbox.";

fn config(args: Value, device: &str, start: bool) -> Result<ImapOtpConfig, String> {
    if args["device_id"].as_str() != Some(device) {
        return Err("The saved account belongs to a different device profile.".into());
    }
    // serde's deserialization errors can contain the offending input.
    let mut cfg: ImapOtpConfig = serde_json::from_value(args).map_err(|_| INVALID)?;
    if !cfg.use_tls
        || (start && !cfg.enabled)
        || cfg.host.len() > 253
        || !cfg
            .host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
        || [&cfg.username, &cfg.password, &cfg.mailbox]
            .iter()
            .any(|s| s.len() > 1024 || s.chars().any(char::is_control))
        || cfg.validate().is_err()
    {
        cfg.password.zeroize();
        return Err(INVALID.into());
    }
    Ok(cfg)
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
    let device = engine.device_id().to_hex();
    match op {
        "state" => {}
        "test" => {
            let mut cfg = match config(args, &device, false) {
                Ok(cfg) => cfg,
                Err(issue) => return Ok(json!({"verified": false, "issue": issue})),
            };
            // Bound the entire operation, in addition to per-command timeouts.
            let result = tokio::time::timeout(Duration::from_secs(30), test_imap_connection(&cfg))
                .await
                .unwrap_or(Err(ImapError::Timeout));
            cfg.password.zeroize();
            return Ok(diagnostic(result));
        }
        "start" | "resume" => {
            if !engine.otp_config().enabled {
                engine.stop_imap_watcher();
            } else {
                // Preserve the watcher's seen-UID cache on foreground transitions.
                let mut cfg = config(args, &device, true)?;
                if op == "start" || !engine.imap_watcher_running() {
                    engine.start_imap_watcher(cfg).map_err(|_| INVALID)?;
                } else {
                    cfg.password.zeroize();
                }
                // A concurrent change to the global OTP switch takes precedence.
                if !engine.otp_config().enabled {
                    engine.stop_imap_watcher();
                }
            }
        }
        "stop" => engine.stop_imap_watcher(),
        _ => return Err("Unknown mail operation.".into()),
    }
    Ok(json!({
        "device_id": device,
        "otp_enabled": engine.otp_config().enabled,
        "running": engine.imap_watcher_running(),
    }))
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
        assert!(cfg.use_tls && cfg.use_idle);
        assert_eq!((cfg.port, cfg.mailbox.as_str()), (993, "INBOX"));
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

        // Only a local TLS socket is reachable. No login or clipboard access.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut account = sample();
        account["host"] = json!("127.0.0.1");
        account["port"] = json!(listener.local_addr().unwrap().port());
        account["device_id"] = state["device_id"].clone();
        let request = |op: &'static str| handle(engine.clone(), op, account.clone());
        let started = request("start").await.unwrap();
        assert_eq!(started["running"], true);
        assert!(!started.to_string().contains("synthetic secret"));
        let mut master = engine.otp_config();
        master.enabled = false;
        engine.set_otp_config(master.clone()).unwrap();
        assert!(!engine.imap_watcher_running());
        assert_eq!(request("resume").await.unwrap()["running"], false);
        master.enabled = true;
        engine.set_otp_config(master).unwrap();
        assert_eq!(request("resume").await.unwrap()["running"], true);
        assert_eq!(request("stop").await.unwrap()["running"], false);
        engine.shutdown();
    }
}
