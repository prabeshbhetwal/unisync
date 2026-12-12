//! Standard Chrome / Chromium / Firefox WebExtensions Native Messaging host.
//!
//! Wire framing (RFC / MDN Native Messaging protocol):
//! - Each message on stdin/stdout begins with a 4-byte unsigned little-endian integer
//!   specifying the byte length of the UTF-8 JSON payload that immediately follows.
//! - Messages larger than 1 MiB (`MAX_NATIVE_MESSAGE_BYTES`) are rejected immediately.
//!
//! Supported operations (`op` / `type` / `action` / `cmd`):
//! - `ping`
//! - `list` (`query?`, `smart_lens?`, `pinned_only?`, `limit?`)
//! - `copy` (`text`)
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
use unisync_protocol::OtpChannel;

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
        let resp = handle_native_message(data_dir, &msg).await;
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
                    pinned_only,
                    limit,
                },
            )
            .await
        }
        "copy" => match msg.get("text").and_then(Value::as_str) {
            Some(text) => {
                forward_ipc(
                    data_dir,
                    req_id.clone(),
                    IpcRequest::CopyText {
                        text: text.to_string(),
                    },
                )
                .await
            }
            None => err_envelope(req_id.clone(), "missing required string field 'text'"),
        },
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
}
