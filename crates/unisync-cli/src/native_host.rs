//! Standard Chrome / Chromium / Firefox WebExtensions Native Messaging host.
//!
//! Wire framing (RFC / MDN Native Messaging protocol):
//! - Each message on stdin/stdout begins with a 4-byte unsigned little-endian integer
//!   specifying the byte length of the UTF-8 JSON payload that immediately follows.
//! - Messages larger than 1 MiB (`MAX_NATIVE_MESSAGE_BYTES`) are rejected immediately.
//!
//! Supported operations (`op` / `type` / `action` / `cmd`):
//! - `ping`
//! - `list` (`query?`, `smart_lens?`, `space?` (`"personal"` | `"work"` | `"all"`), `pinned_only?`, `limit?`)
//! - `get_text` (`item_id`)
//! - `copy` (`text`, `browser_profile_hint?`, `tab_domain?` / `domain?`, `space?` (`"personal"` | `"work"`))
//! - `set_space` (`item_id`, `space` (`"personal"` | `"work"`))
//! - `list_space_rules`
//! - `active_otps`
//! - `consume_otp` (`item_id`, `burn?`)
//! - `dismiss_otp` (`item_id`, `suppress_sender?`)
//! - `capture_otp` (`input` object or flat `raw_text`/`title`/`sender`/`app_id`/`app_name`/`channel`/`received_at_ms`)
//! - `pin` (`item_id`, `pinned?` default `true`)
//! - `delete` (`item_id`, `local_only?` default `false`)
//! - `restore` (`item_id`)

use crate::ipc::{transact, IpcRequest};
use serde_json::{json, Value};
use std::io;
use std::path::Path;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use unisync_core::OtpCaptureInput;
use unisync_protocol::{OtpChannel, SpaceId};

/// Chrome/Firefox WebExtensions Native Messaging hard message cap (1 MiB).
pub const MAX_NATIVE_MESSAGE_BYTES: usize = 1024 * 1024;

/// Reads one 4-byte little-endian length-prefixed UTF-8 JSON message.
/// Returns `Ok(None)` on clean EOF at a message boundary.
pub async fn read_native_message<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> io::Result<Option<Value>> {
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(err),
    }
    let msg_len = u32::from_le_bytes(len_buf) as usize;
    if msg_len == 0 || msg_len > MAX_NATIVE_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("native messaging frame length {msg_len} out of bounds"),
        ));
    }
    let mut payload = vec![0u8; msg_len];
    reader.read_exact(&mut payload).await?;
    let val: Value = serde_json::from_slice(&payload)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("invalid JSON: {e}")))?;
    Ok(Some(val))
}

/// Writes one 4-byte little-endian length-prefixed UTF-8 JSON message and flushes.
pub async fn write_native_message<W: AsyncWrite + Unpin>(
    writer: &mut W,
    value: &Value,
) -> io::Result<()> {
    let payload = serde_json::to_vec(value)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("JSON encode error: {e}")))?;
    if payload.len() > MAX_NATIVE_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "native messaging response exceeds 1 MiB limit",
        ));
    }
    let len_bytes = (payload.len() as u32).to_le_bytes();
    writer.write_all(&len_bytes).await?;
    writer.write_all(&payload).await?;
    writer.flush().await?;
    Ok(())
}

/// Keeps a reply within the browser's limit. A long history list loses its oldest entries,
/// so every entry returned is still complete; anything else becomes an error reply.
fn fit_native_reply(mut reply: Value) -> Value {
    let size = |value: &Value| serde_json::to_vec(value).map_or(usize::MAX, |v| v.len());
    if size(&reply) <= MAX_NATIVE_MESSAGE_BYTES {
        return reply;
    }
    let id = reply.get("id").cloned();
    if let Some(Value::Array(items)) = reply.get_mut("data").map(Value::take) {
        reply["data"] = json!([]);
        reply["truncated"] = json!(true);
        reply["omitted"] = json!(items.len());
        let mut used = size(&reply);
        let total = items.len();
        let kept: Vec<Value> = items
            .into_iter()
            .take_while(|item| {
                used = used.saturating_add(size(item).saturating_add(1));
                used <= MAX_NATIVE_MESSAGE_BYTES
            })
            .collect();
        if !kept.is_empty() {
            reply["omitted"] = json!(total - kept.len());
            reply["data"] = Value::Array(kept);
            return reply;
        }
    }
    err_envelope(id, "the reply is too large for the browser; open this item in UniSync")
}

/// Runs the Native Messaging stdio loop over arbitrary async streams (enabling deterministic unit tests).
pub async fn serve_native_host_io<R, W>(
    reader: &mut R,
    writer: &mut W,
    data_dir: &Path,
) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    while let Some(msg) = read_native_message(reader).await? {
        let resp = fit_native_reply(handle_native_message(data_dir, &msg).await);
        write_native_message(writer, &resp).await?;
    }
    Ok(())
}

/// Runs the Native Messaging host bound to process `stdin` / `stdout`.
pub async fn run_native_host_stdio(data_dir: &Path) -> io::Result<()> {
    let mut stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    serve_native_host_io(&mut stdin, &mut stdout, data_dir).await
}

/// Dispatches a single Native Messaging JSON object against the running UniSync local IPC server.
pub async fn handle_native_message(data_dir: &Path, msg: &Value) -> Value {
    let req_id = msg.get("id").cloned();
    let op = msg
        .get("op")
        .or_else(|| msg.get("type"))
        .or_else(|| msg.get("action"))
        .or_else(|| msg.get("cmd"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");

    let response = match op {
        "ping" => match transact(data_dir, IpcRequest::Status).await {
            Ok(resp) if resp.ok => ok_envelope(
                req_id.clone(),
                json!({
                    "pong": true,
                    "desktop_active": true,
                    "version": env!("CARGO_PKG_VERSION"),
                    "status": resp.data,
                }),
            ),
            _ => ok_envelope(
                req_id.clone(),
                json!({
                    "pong": true,
                    "desktop_active": false,
                    "version": env!("CARGO_PKG_VERSION"),
                }),
            ),
        },
        "list" => {
            let query = msg
                .get("query")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let smart_lens = msg
                .get("smart_lens")
                .or_else(|| msg.get("lens"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let space = msg
                .get("space")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let pinned_only = msg
                .get("pinned_only")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let limit = msg
                .get("limit")
                .and_then(Value::as_u64)
                .map(|n| n.clamp(1, 500) as u32)
                .unwrap_or(50);
            forward_ipc(
                data_dir,
                req_id.clone(),
                IpcRequest::History {
                    query,
                    smart_lens,
                    space,
                    pinned_only,
                    limit,
                },
            )
            .await
        }
        "get_text" => match extract_item_id(msg) {
            Some(item_id) => {
                forward_ipc(data_dir, req_id.clone(), IpcRequest::GetPasteText { item_id }).await
            }
            None => err_envelope(req_id.clone(), "missing required string field 'item_id'"),
        },
        "copy" => match msg.get("text").and_then(Value::as_str) {
            Some(text) => {
                let browser_profile_hint = msg
                    .get("browser_profile_hint")
                    .or_else(|| msg.get("browserProfileHint"))
                    .or_else(|| msg.get("browser_profile"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let tab_domain = msg
                    .get("tab_domain")
                    .or_else(|| msg.get("tabDomain"))
                    .or_else(|| msg.get("domain"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let space = match parse_optional_copy_space(msg.get("space")) {
                    Ok(s) => s,
                    Err(err) => return err_envelope(req_id, err),
                };
                forward_ipc(
                    data_dir,
                    req_id.clone(),
                    IpcRequest::CopyText {
                        text: text.to_string(),
                        browser_profile_hint,
                        tab_domain,
                        space,
                    },
                )
                .await
            }
            None => err_envelope(req_id.clone(), "missing required string field 'text'"),
        },
        "set_space" => match extract_item_id(msg) {
            Some(item_id) => match parse_required_space(msg.get("space")) {
                Ok(space) => {
                    forward_ipc(
                        data_dir,
                        req_id.clone(),
                        IpcRequest::SetItemSpace { item_id, space },
                    )
                    .await
                }
                Err(err) => err_envelope(req_id.clone(), err),
            },
            None => err_envelope(req_id.clone(), "missing required string field 'item_id'"),
        },
        "list_space_rules" => {
            forward_ipc(data_dir, req_id.clone(), IpcRequest::ListSpaceRules).await
        }
        "active_otps" => forward_ipc(data_dir, req_id.clone(), IpcRequest::ActiveOtps).await,
        "consume_otp" => match extract_item_id(msg) {
            Some(item_id) => {
                let burn = msg.get("burn").and_then(Value::as_bool).unwrap_or(false);
                forward_ipc(data_dir, req_id.clone(), IpcRequest::ConsumeOtp { item_id, burn })
                    .await
            }
            None => err_envelope(req_id.clone(), "missing required string field 'item_id'"),
        },
        "dismiss_otp" => match extract_item_id(msg) {
            Some(item_id) => {
                let suppress_sender = msg
                    .get("suppress_sender")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                forward_ipc(
                    data_dir,
                    req_id.clone(),
                    IpcRequest::DismissOtp {
                        item_id,
                        suppress_sender,
                    },
                )
                .await
            }
            None => err_envelope(req_id.clone(), "missing required string field 'item_id'"),
        },
        "capture_otp" => match parse_capture_otp_input(msg) {
            Ok(input) => {
                forward_ipc(data_dir, req_id.clone(), IpcRequest::CaptureOtp { input }).await
            }
            Err(err) => err_envelope(req_id.clone(), err),
        },
        "pin" => match extract_item_id(msg) {
            Some(item_id) => {
                let pinned = msg.get("pinned").and_then(Value::as_bool).unwrap_or(true);
                forward_ipc(data_dir, req_id.clone(), IpcRequest::Pin { item_id, pinned }).await
            }
            None => err_envelope(req_id.clone(), "missing required string field 'item_id'"),
        },
        "delete" => match extract_item_id(msg) {
            Some(item_id) => {
                let local_only = msg
                    .get("local_only")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                forward_ipc(
                    data_dir,
                    req_id.clone(),
                    IpcRequest::Delete {
                        item_id,
                        local_only,
                    },
                )
                .await
            }
            None => err_envelope(req_id.clone(), "missing required string field 'item_id'"),
        },
        "restore" => match extract_item_id(msg) {
            Some(item_id) => {
                forward_ipc(data_dir, req_id.clone(), IpcRequest::Restore { item_id }).await
            }
            None => err_envelope(req_id.clone(), "missing required string field 'item_id'"),
        },
        "" => err_envelope(req_id.clone(), "missing required field 'op'"),
        other => err_envelope(req_id.clone(), format!("unsupported native-host op '{other}'")),
    };

    response
}

fn extract_item_id(msg: &Value) -> Option<String> {
    msg.get("item_id")
        .or_else(|| msg.get("itemId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn parse_optional_copy_space(raw: Option<&Value>) -> Result<Option<SpaceId>, String> {
    let Some(val) = raw else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let s = val
        .as_str()
        .ok_or_else(|| "field 'space' must be a string ('personal' or 'work')".to_string())?
        .trim();
    if s.is_empty() || s.eq_ignore_ascii_case("auto") || s.eq_ignore_ascii_case("all") {
        return Ok(None);
    }
    parse_strict_space(s).map(Some)
}

fn parse_required_space(raw: Option<&Value>) -> Result<SpaceId, String> {
    let s = raw
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required string field 'space' ('personal' or 'work')".to_string())?;
    parse_strict_space(s)
}

fn parse_strict_space(raw: &str) -> Result<SpaceId, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "personal" => Ok(SpaceId::Personal),
        "work" => Ok(SpaceId::Work),
        _ => Err(format!(
            "invalid space '{raw}' (expected 'personal' or 'work')"
        )),
    }
}

fn parse_capture_otp_input(msg: &Value) -> Result<OtpCaptureInput, String> {
    if let Some(nested) = msg.get("input") {
        return serde_json::from_value::<OtpCaptureInput>(nested.clone())
            .map_err(|e| format!("invalid capture_otp input: {e}"));
    }
    let raw_text = msg
        .get("raw_text")
        .or_else(|| msg.get("text"))
        .and_then(Value::as_str)
        .ok_or_else(|| "missing required string field 'raw_text'".to_string())?
        .to_string();
    let title = msg
        .get("title")
        .and_then(Value::as_str)
        .map(str::to_string);
    let sender = msg
        .get("sender")
        .and_then(Value::as_str)
        .map(str::to_string);
    let app_id = msg
        .get("app_id")
        .and_then(Value::as_str)
        .map(str::to_string);
    let app_name = msg
        .get("app_name")
        .and_then(Value::as_str)
        .map(str::to_string);
    let channel = msg
        .get("channel")
        .and_then(Value::as_str)
        .and_then(OtpChannel::from_str_loose)
        .unwrap_or(OtpChannel::Clipboard);
    let received_at_ms = msg
        .get("received_at_ms")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    Ok(OtpCaptureInput {
        raw_text,
        title,
        sender,
        app_id,
        app_name,
        channel,
        received_at_ms,
    })
}

async fn forward_ipc(data_dir: &Path, req_id: Option<Value>, req: IpcRequest) -> Value {
    match transact(data_dir, req).await {
        Ok(resp) if resp.ok => ok_envelope(req_id, resp.data),
        Ok(resp) => err_envelope(
            req_id,
            resp.error.unwrap_or_else(|| "UniSync IPC error".into()),
        ),
        Err(_) => err_envelope(
            req_id,
            "UniSync Desktop or daemon is not running for this data directory",
        ),
    }
}

fn ok_envelope(req_id: Option<Value>, data: Value) -> Value {
    let mut obj = json!({
        "ok": true,
        "data": data,
    });
    if let Some(id) = req_id {
        obj["id"] = id;
    }
    obj
}

fn err_envelope(req_id: Option<Value>, error: impl Into<String>) -> Value {
    let mut obj = json!({
        "ok": false,
        "error": error.into(),
    });
    if let Some(id) = req_id {
        obj["id"] = id;
    }
    obj
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::serve_owner_ipc;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use unisync_core::{EngineConfig, UniSyncEngine};
    use unisync_protocol::PlatformKind;

    #[tokio::test]
    async fn framing_roundtrips_and_rejects_oversized_messages() {
        let (mut tx, mut rx) = tokio::io::duplex(4096);
        let msg = json!({ "id": 7, "op": "ping" });
        write_native_message(&mut tx, &msg).await.unwrap();
        let decoded = read_native_message(&mut rx).await.unwrap().unwrap();
        assert_eq!(decoded, msg);

        // Oversized length prefix (> 1 MiB) must be rejected immediately without allocating
        let bad_len = ((MAX_NATIVE_MESSAGE_BYTES as u32) + 1).to_le_bytes();
        tx.write_all(&bad_len).await.unwrap();
        tx.flush().await.unwrap();
        let err = read_native_message(&mut rx).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[tokio::test]
    async fn native_host_bridges_all_operations_over_framed_stdio_to_live_ipc() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = EngineConfig::default_for(
            dir.path().to_path_buf(),
            "NativeHostTest".into(),
            PlatformKind::Linux,
        );
        cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;

        let engine = UniSyncEngine::start(cfg).await.unwrap();
        let _ipc = serve_owner_ipc(engine.clone(), dir.path()).await.unwrap();

        let (mut client_write, mut host_read) = tokio::io::duplex(65536);
        let (mut host_write, mut client_read) = tokio::io::duplex(65536);
        let data_dir = dir.path().to_path_buf();
        let host_task = tokio::spawn(async move {
            serve_native_host_io(&mut host_read, &mut host_write, &data_dir).await
        });

        // 1. ping
        write_native_message(&mut client_write, &json!({ "id": "p1", "op": "ping" }))
            .await
            .unwrap();
        let pong = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(pong["ok"], true);
        assert_eq!(pong["id"], "p1");
        assert_eq!(pong["data"]["desktop_active"], true);
        let spaces = engine.get_spaces_state();
        assert_eq!(pong["data"]["status"]["spaces_enabled"], spaces.enabled);
        assert_eq!(pong["data"]["status"]["work_safe"], spaces.work_safe);

        // 2. copy + list + pin + delete + restore
        write_native_message(
            &mut client_write,
            &json!({ "id": "c1", "op": "copy", "text": "Reach alice@unisync.org" }),
        )
        .await
        .unwrap();
        let copied = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(copied["ok"], true);
        let copied_id = copied["data"]["id"].as_str().unwrap().to_string();

        write_native_message(
            &mut client_write,
            &json!({ "op": "list", "smart_lens": "web_contacts", "limit": 10 }),
        )
        .await
        .unwrap();
        let listed = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(listed["ok"], true);
        assert_eq!(listed["data"].as_array().unwrap().len(), 1);
        assert_eq!(listed["data"][0]["smart_lens"], "web_contacts");

        write_native_message(
            &mut client_write,
            &json!({ "op": "pin", "item_id": copied_id, "pinned": true }),
        )
        .await
        .unwrap();
        let pinned = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(pinned["ok"], true);
        assert_eq!(pinned["data"]["pinned"], true);

        write_native_message(
            &mut client_write,
            &json!({ "op": "delete", "item_id": copied_id, "local_only": false }),
        )
        .await
        .unwrap();
        let deleted = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(deleted["ok"], true);
        assert_eq!(deleted["data"]["deleted"], true);

        write_native_message(
            &mut client_write,
            &json!({ "op": "restore", "item_id": copied_id }),
        )
        .await
        .unwrap();
        let restored = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(restored["ok"], true);
        assert_eq!(restored["data"]["restored"], true);

        // 3. capture_otp + active_otps + consume_otp + dismiss_otp
        write_native_message(
            &mut client_write,
            &json!({
                "op": "capture_otp",
                "raw_text": "Your GitHub verification code is 519284. Valid for 5 minutes.",
                "sender": "GitHub",
                "channel": "sms"
            }),
        )
        .await
        .unwrap();
        let otp_cap = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(otp_cap["ok"], true);
        let otp_id = otp_cap["data"]["id"].as_str().unwrap().to_string();
        assert_eq!(otp_cap["data"]["otp_info"]["normalized_code"], "519284");

        write_native_message(&mut client_write, &json!({ "op": "active_otps" }))
            .await
            .unwrap();
        let active = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(active["ok"], true);
        assert_eq!(active["data"].as_array().unwrap().len(), 1);

        write_native_message(
            &mut client_write,
            &json!({ "op": "consume_otp", "item_id": otp_id, "burn": false }),
        )
        .await
        .unwrap();
        let consumed = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(consumed["ok"], true);
        assert_eq!(consumed["data"]["consumed"], true);

        write_native_message(
            &mut client_write,
            &json!({ "op": "dismiss_otp", "item_id": otp_id, "suppress_sender": false }),
        )
        .await
        .unwrap();
        let dismissed = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(dismissed["ok"], true);
        assert_eq!(dismissed["data"]["dismissed"], true);

        write_native_message(&mut client_write, &json!({ "op": "active_otps" }))
            .await
            .unwrap();
        let active_after = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert!(active_after["data"].as_array().unwrap().is_empty());

        // Close stdin -> host exits cleanly
        drop(client_write);
        host_task.await.unwrap().unwrap();
        engine.shutdown();
    }

    #[tokio::test]
    async fn native_host_supports_space_context_auto_routing_filtering_and_reassignment() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = EngineConfig::default_for(
            dir.path().to_path_buf(),
            "NativeSpaceTest".into(),
            PlatformKind::MacOs,
        );
        cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;

        let engine = UniSyncEngine::start(cfg).await.unwrap();
        engine
            .storage()
            .upsert_space_routing_rule(&unisync_core::SpaceRoutingRule {
                rule_id: "corp-domain".into(),
                match_kind: unisync_core::SpaceRuleMatchKind::Domain,
                pattern: "acme.internal".into(),
                target_space: SpaceId::Work,
                priority: 5,
                enabled: true,
            })
            .unwrap();
        let _ipc = serve_owner_ipc(engine.clone(), dir.path()).await.unwrap();

        let (mut client_write, mut host_read) = tokio::io::duplex(65536);
        let (mut host_write, mut client_read) = tokio::io::duplex(65536);
        let data_dir = dir.path().to_path_buf();
        let host_task = tokio::spawn(async move {
            serve_native_host_io(&mut host_read, &mut host_write, &data_dir).await
        });

        // 1. list_space_rules exposes configured rules cleanly
        write_native_message(
            &mut client_write,
            &json!({ "id": "r1", "op": "list_space_rules" }),
        )
        .await
        .unwrap();
        let rules = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(rules["ok"], true);
        assert_eq!(rules["data"].as_array().unwrap().len(), 1);
        assert_eq!(rules["data"][0]["rule_id"], "corp-domain");

        // 2. copy with browser_profile_hint -> auto-routed to Work
        write_native_message(
            &mut client_write,
            &json!({
                "id": "w1",
                "op": "copy",
                "text": "deploy staging release",
                "browser_profile_hint": "Work Profile"
            }),
        )
        .await
        .unwrap();
        let w1 = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(w1["ok"], true);
        assert_eq!(w1["data"]["space"], "work");

        // 3. copy with custom rule tab_domain -> auto-routed to Work
        write_native_message(
            &mut client_write,
            &json!({
                "id": "w2",
                "op": "copy",
                "text": "internal runbook note",
                "tab_domain": "docs.acme.internal"
            }),
        )
        .await
        .unwrap();
        let w2 = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(w2["ok"], true);
        assert_eq!(w2["data"]["space"], "work");
        assert_eq!(w2["data"]["space_routing_tier"], "rule_match");

        // 4. copy with domain alias (`linear.app` built-in heuristic) -> Work
        write_native_message(
            &mut client_write,
            &json!({
                "id": "w3",
                "op": "copy",
                "text": "PRO-46 milestone tracker",
                "domain": "linear.app"
            }),
        )
        .await
        .unwrap();
        let w3 = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(w3["ok"], true);
        assert_eq!(w3["data"]["space"], "work");

        // 5. copy with explicit space="personal" overrides work tab_domain
        write_native_message(
            &mut client_write,
            &json!({
                "id": "p1",
                "op": "copy",
                "text": "personal grocery list",
                "tab_domain": "linear.app",
                "space": "personal"
            }),
        )
        .await
        .unwrap();
        let p1 = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(p1["ok"], true);
        assert_eq!(p1["data"]["space"], "personal");
        let p1_id = p1["data"]["id"].as_str().unwrap().to_string();

        // 6. legacy copy without space/hints still succeeds and defaults to personal
        write_native_message(
            &mut client_write,
            &json!({ "id": "p2", "op": "copy", "text": "legacy extension clip" }),
        )
        .await
        .unwrap();
        let p2 = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(p2["ok"], true);
        assert_eq!(p2["data"]["space"], "personal");

        // 7. invalid space rejected cleanly
        write_native_message(
            &mut client_write,
            &json!({ "id": "bad", "op": "copy", "text": "x", "space": "mars" }),
        )
        .await
        .unwrap();
        let bad = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(bad["ok"], false);

        // 8. list filtered by space="work", space="personal", and space="all"
        write_native_message(
            &mut client_write,
            &json!({ "op": "list", "space": "work", "limit": 20 }),
        )
        .await
        .unwrap();
        let work_list = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(work_list["ok"], true);
        let work_items = work_list["data"].as_array().unwrap();
        assert_eq!(work_items.len(), 3);
        assert!(work_items.iter().all(|i| i["space"] == "work"));

        write_native_message(
            &mut client_write,
            &json!({ "op": "list", "space": "personal", "limit": 20 }),
        )
        .await
        .unwrap();
        let personal_list = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(personal_list["ok"], true);
        let personal_items = personal_list["data"].as_array().unwrap();
        assert_eq!(personal_items.len(), 2);
        assert!(personal_items.iter().all(|i| i["space"] == "personal"));

        write_native_message(
            &mut client_write,
            &json!({ "op": "list", "space": "all", "limit": 20 }),
        )
        .await
        .unwrap();
        let all_list = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(all_list["ok"], true);
        assert_eq!(all_list["data"].as_array().unwrap().len(), 5);

        // 9. set_space reassigns item from personal -> work
        write_native_message(
            &mut client_write,
            &json!({ "op": "set_space", "item_id": p1_id, "space": "work" }),
        )
        .await
        .unwrap();
        let moved = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(moved["ok"], true);
        assert_eq!(moved["data"]["space"], "work");

        write_native_message(
            &mut client_write,
            &json!({ "op": "list", "space": "work", "limit": 20 }),
        )
        .await
        .unwrap();
        let work_after = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(work_after["data"].as_array().unwrap().len(), 4);

        drop(client_write);
        host_task.await.unwrap().unwrap();
        engine.shutdown();
    }

    #[tokio::test]
    async fn get_text_returns_full_spilled_text_and_rejects_hidden_or_oversized_clips() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = EngineConfig::default_for(
            dir.path().to_path_buf(),
            "TextHost".into(),
            PlatformKind::Linux,
        );
        cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        let engine = UniSyncEngine::start(cfg).await.unwrap();
        let _ipc = serve_owner_ipc(engine.clone(), dir.path()).await.unwrap();

        let text = "é".repeat(50_000);
        let clip = engine
            .capture_local_text(
                text.clone(),
                None,
                None,
                &unisync_core::ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .unwrap();
        let id = clip.id.to_string();
        let list = handle_native_message(dir.path(), &json!({ "op": "list" })).await;
        assert_eq!(list["data"][0]["id"], id);
        assert_eq!(list["data"][0]["preview"].as_str().unwrap().len(), 8192);
        let request = json!({ "op": "get_text", "item_id": id });
        let reply = fit_native_reply(handle_native_message(dir.path(), &request).await);
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["data"]["text"].as_str(), Some(text.as_str()));
        let deleted = handle_native_message(
            dir.path(),
            &json!({ "op": "delete", "item_id": id, "local_only": true }),
        )
        .await;
        assert_eq!(deleted["ok"], true);
        let deleted_text = handle_native_message(dir.path(), &request).await;
        assert_eq!(deleted_text["ok"], false);

        // Below the raw byte cap, but above it once the JSON frame escapes quotation marks.
        let oversized = engine
            .capture_local_text(
                "\"".repeat(550_000),
                None,
                None,
                &unisync_core::ClipboardProbe::default(),
            )
            .await
            .unwrap()
            .unwrap();
        let request = json!({ "op": "get_text", "item_id": oversized.id.to_string() });
        let reply = fit_native_reply(handle_native_message(dir.path(), &request).await);
        assert_eq!(reply["ok"], false);
        assert!(reply["data"].is_null());
        engine.shutdown();
    }

    #[tokio::test]
    async fn oversized_replies_are_shortened_instead_of_ending_the_host() {
        let items: Vec<Value> = (0..40)
            .map(|n| json!({ "id": n, "preview": "x".repeat(64 * 1024) }))
            .collect();
        let fitted = fit_native_reply(ok_envelope(Some(json!(9)), Value::Array(items)));
        let kept = fitted["data"].as_array().unwrap().len();
        assert_eq!(fitted["id"], 9);
        assert_eq!(fitted["truncated"], true);
        assert_eq!(fitted["omitted"], 40 - kept);
        assert!(kept > 0 && kept < 40);
        assert_eq!(fitted["data"][0]["id"], 0);

        let (mut tx, mut rx) = tokio::io::duplex(2 * MAX_NATIVE_MESSAGE_BYTES);
        write_native_message(&mut tx, &fitted).await.unwrap();
        assert!(read_native_message(&mut rx).await.unwrap().is_some());

        let huge = ok_envelope(None, json!("y".repeat(2 * MAX_NATIVE_MESSAGE_BYTES)));
        assert_eq!(fit_native_reply(huge)["ok"], false);
    }

    #[tokio::test]
    async fn the_host_keeps_answering_after_an_oversized_reply() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = EngineConfig::default_for(
            dir.path().to_path_buf(),
            "OversizedHost".into(),
            PlatformKind::Linux,
        );
        cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        let engine = UniSyncEngine::start(cfg).await.unwrap();
        let _ipc = serve_owner_ipc(engine.clone(), dir.path()).await.unwrap();
        // 200 previews of 8 KiB are well past the 1 MiB reply limit.
        for n in 0..200 {
            engine
                .capture_local_text(
                    format!("{n} {}", "words ".repeat(1500)),
                    None,
                    None,
                    &unisync_core::ClipboardProbe::default(),
                )
                .await
                .unwrap();
        }

        let (mut client_write, mut host_read) = tokio::io::duplex(65536);
        let (mut host_write, mut client_read) = tokio::io::duplex(65536);
        let data_dir = dir.path().to_path_buf();
        let host = tokio::spawn(async move {
            serve_native_host_io(&mut host_read, &mut host_write, &data_dir).await
        });
        write_native_message(&mut client_write, &json!({ "id": "big", "op": "list", "limit": 500 }))
            .await
            .unwrap();
        let listed = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(listed["ok"], true, "{listed}");
        assert_eq!(listed["truncated"], true);
        write_native_message(&mut client_write, &json!({ "id": "next", "op": "ping" }))
            .await
            .unwrap();
        let pong = read_native_message(&mut client_read).await.unwrap().unwrap();
        assert_eq!(pong["id"], "next");
        assert_eq!(pong["ok"], true);
        drop(client_write);
        host.await.unwrap().unwrap();
        engine.shutdown();
    }
}
