//! Authenticated Model Context Protocol (MCP) server for UniSync.
//!
//! Security guarantees:
//! - Disabled by default; explicitly launched via `unisync-mcp --stdio` or `--http 127.0.0.1:PORT`.
//! - HTTP mode binds strictly to loopback and requires a 256-bit `Authorization: Bearer <token>`
//!   stored with `0600` permissions in `<data_dir>/mcp-token` (constant-time comparison).
//! - `add_to_clipboard` defaults to `sync_to_circle = false` (local-only) so AI agents
//!   never unexpectedly broadcast generated text to other devices unless explicitly opted in.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use subtle::ConstantTimeEq;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use unisync_core::{
    HlcClock, PlatformSecretVault, SearchFilter, Storage,
};
use unisync_protocol::{PasteRecord, PasteRepresentation, PasteType};
use uuid::Uuid;

pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

#[derive(Debug, Deserialize)]
pub struct JsonRpcRequest {
    #[allow(dead_code)]
    pub jsonrpc: String,
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
}

/// Core MCP handler backed directly by the SQLCipher-encrypted UniSync database.
pub struct McpHandler {
    storage: Storage,
    clock: HlcClock,
    device_id: unisync_protocol::DeviceId,
}

impl McpHandler {
    pub fn open(data_dir: &Path) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        std::fs::create_dir_all(data_dir)?;
        let vault = PlatformSecretVault::new(data_dir.join("identity.vault"));
        let identity = vault.load_or_create_identity()?;
        let device_id = identity.device_id();
        let storage = Storage::open(data_dir.join("unisync.db"), identity.db_master_key())?;
        let clock = storage.restored_clock(device_id)?;
        Ok(Self {
            storage,
            clock,
            device_id,
        })
    }

    pub fn handle_request(&self, req: &JsonRpcRequest) -> Option<JsonRpcResponse> {
        // JSON-RPC notifications have no `id` and receive no response
        let id = req.id.clone()?;
        let resp = match req.method.as_str() {
            "initialize" => ok_rpc(
                id,
                json!({
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": { "tools": {} },
                    "serverInfo": {
                        "name": "unisync-mcp",
                        "version": env!("CARGO_PKG_VERSION"),
                    }
                }),
            ),
            "ping" => ok_rpc(id, json!({})),
            "tools/list" => ok_rpc(id, json!({ "tools": tool_definitions() })),
            "tools/call" => self.handle_tool_call(id, &req.params),
            other => err_rpc(id, -32601, format!("method not found: {other}")),
        };
        Some(resp)
    }

    fn handle_tool_call(&self, id: Value, params: &Value) -> JsonRpcResponse {
        let Some(name) = params.get("name").and_then(|v| v.as_str()) else {
            return err_rpc(id, -32602, "missing tool name".into());
        };
        let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));

        let result = match name {
            "search_clipboard" => self.tool_search_clipboard(&args),
            "get_paste_item" => self.tool_get_paste_item(&args),
            "list_tags" => self.tool_list_tags(),
            "clipboard_stats" => self.tool_clipboard_stats(),
            "add_to_clipboard" => self.tool_add_to_clipboard(&args),
            other => Err(format!("unknown tool: {other}")),
        };

        match result {
            Ok(data) => ok_rpc(
                id,
                json!({
                    "content": [{
                        "type": "text",
                        "text": serde_json::to_string_pretty(&data).unwrap_or_default()
                    }],
                    "isError": false
                }),
            ),
            Err(msg) => ok_rpc(
                id,
                json!({
                    "content": [{ "type": "text", "text": msg }],
                    "isError": true
                }),
            ),
        }
    }

    fn tool_search_clipboard(&self, args: &Value) -> Result<Value, String> {
        let query = args
            .get("query")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .filter(|s| !s.trim().is_empty());
        let pinned_only = args
            .get("pinned_only")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let limit = args
            .get("limit")
            .and_then(|v| v.as_u64())
            .unwrap_or(20)
            .clamp(1, 100) as u32;

        let items = self
            .storage
            .search_items(&SearchFilter {
                query,
                pinned_only,
                limit,
                ..Default::default()
            })
            .map_err(|e| e.to_string())?;

        let list: Vec<Value> = items
            .into_iter()
            .map(|r| {
                json!({
                    "id": r.id.to_string(),
                    "primary_type": format!("{:?}", r.primary_type),
                    "preview": r.plain_text_preview().unwrap_or_default(),
                    "pinned": r.is_pinned,
                    "tags": r.tags,
                    "source_app": r.source_app_name,
                    "size_bytes": r.total_size_bytes,
                    "updated_ms": r.updated_hlc.physical_ms,
                })
            })
            .collect();
        Ok(json!({ "items": list, "count": list.len() }))
    }

    fn tool_get_paste_item(&self, args: &Value) -> Result<Value, String> {
        let id_str = args
            .get("item_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "missing item_id".to_string())?;
        let id = Uuid::parse_str(id_str).map_err(|e| e.to_string())?;
        let rec = self
            .storage
            .get_item(id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "item not found".to_string())?;
        let html = rec
            .representations
            .iter()
            .find(|r| r.rep_type == PasteType::Html)
            .and_then(|r| r.inline_data.as_ref())
            .and_then(|b| std::str::from_utf8(b).ok())
            .map(|s| s.to_string());
        Ok(json!({
            "id": rec.id.to_string(),
            "primary_type": format!("{:?}", rec.primary_type),
            "text": rec.plain_text_preview(),
            "html": html,
            "pinned": rec.is_pinned,
            "tags": rec.tags,
            "ocr_text": rec.ocr_text,
            "source_app": rec.source_app_name,
            "is_code_snippet": rec.is_code_snippet,
            "code_language": rec.code_language,
            "size_bytes": rec.total_size_bytes,
            "created_ms": rec.created_hlc.physical_ms,
            "updated_ms": rec.updated_hlc.physical_ms,
        }))
    }

    fn tool_list_tags(&self) -> Result<Value, String> {
        let items = self.storage.all_visible_items().map_err(|e| e.to_string())?;
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for item in items {
            for tag in item.tags {
                *counts.entry(tag).or_insert(0) += 1;
            }
        }
        Ok(json!({ "tags": counts }))
    }

    fn tool_clipboard_stats(&self) -> Result<Value, String> {
        let items = self.storage.all_visible_items().map_err(|e| e.to_string())?;
        let total_items = items.len();
        let pinned_items = items.iter().filter(|i| i.is_pinned).count();
        let total_bytes: u64 = items.iter().map(|i| i.total_size_bytes).sum();
        let circle = self.storage.load_circle_snapshot().ok().flatten();
        Ok(json!({
            "device_id": self.device_id.to_hex(),
            "total_items": total_items,
            "pinned_items": pinned_items,
            "total_size_bytes": total_bytes,
            "circle_members": circle.map(|c| c.latest_epoch.body.members.len()).unwrap_or(1),
        }))
    }

    fn tool_add_to_clipboard(&self, args: &Value) -> Result<Value, String> {
        let text = args
            .get("text")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "missing text".to_string())?
            .to_string();
        let tags: Vec<String> = args
            .get("tags")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        // Default: local-only (`sync_to_circle = false`) so AI agent writes stay private unless requested
        let sync_to_circle = args
            .get("sync_to_circle")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let bytes = text.into_bytes();
        let hash = *blake3::hash(&bytes).as_bytes();
        let size = bytes.len() as u64;
        let hlc = self.clock.tick();
        let rec = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: self.device_id,
            created_hlc: hlc,
            updated_hlc: hlc,
            primary_type: PasteType::Text,
            content_hash: hash,
            representations: vec![PasteRepresentation {
                rep_type: PasteType::Text,
                mime_type: "text/plain; charset=utf-8".into(),
                inline_data: Some(bytes),
                blob_ref: None,
                size_bytes: size,
            }],
            source_app_id: Some("org.unisync.mcp".into()),
            source_app_name: Some("unisync-mcp".into()),
            is_code_snippet: false,
            code_language: None,
            color_info: None,
            is_pinned: false,
            is_deleted: false,
            tags,
            ocr_text: None,
            url_title: None,
            total_size_bytes: size,
            expires_at_ms: None,
            relay_seen: vec![self.device_id],
        };

        if size > unisync_protocol::DEFAULT_MAX_INLINE_BYTES as u64 {
            return Err("clipboard text payload exceeds limit".into());
        }
        let scope = if sync_to_circle {
            unisync_protocol::SharingScope::Circle
        } else {
            unisync_protocol::SharingScope::Local
        };
        let saved = match self.storage.insert_scoped_paste(&rec, &[], true, scope)
            .map_err(|e| e.to_string())? {
            unisync_core::InsertOutcome::Inserted(saved)
            | unisync_core::InsertOutcome::PromotedExisting(saved) => saved,
            _ => return Err("clipboard item was not saved".into()),
        };

        Ok(json!({
            "id": saved.id.to_string(),
            "synced_to_circle": sync_to_circle,
            "size_bytes": size,
        }))
    }
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "search_clipboard",
            "description": "Full-text search across UniSync's encrypted clipboard history.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Optional FTS5 search query" },
                    "pinned_only": { "type": "boolean" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
                }
            }
        },
        {
            "name": "get_paste_item",
            "description": "Retrieve full text, HTML, OCR text, tags, and metadata for one clipboard item.",
            "inputSchema": {
                "type": "object",
                "properties": { "item_id": { "type": "string" } },
                "required": ["item_id"]
            }
        },
        {
            "name": "list_tags",
            "description": "List all clipboard tags and item counts.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "clipboard_stats",
            "description": "Return local encrypted clipboard counts, storage usage, and Device Circle member count.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "add_to_clipboard",
            "description": "Save text to UniSync clipboard history (local-only by default; pass sync_to_circle=true to sync).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "sync_to_circle": { "type": "boolean", "default": false }
                },
                "required": ["text"]
            }
        }
    ])
}

fn ok_rpc(id: Value, result: Value) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: "2.0".into(),
        id,
        result: Some(result),
        error: None,
    }
}

fn err_rpc(id: Value, code: i64, message: String) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: "2.0".into(),
        id,
        result: None,
        error: Some(JsonRpcError { code, message }),
    }
}

/// Runs newline-delimited JSON-RPC 2.0 MCP over `stdin`/`stdout`.
pub async fn run_stdio_server(handler: Arc<McpHandler>) -> std::io::Result<()> {
    let mut reader = BufReader::new(tokio::io::stdin());
    let mut stdout = tokio::io::stdout();
    let mut line = String::new();
    while reader.read_line(&mut line).await? > 0 {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            let resp = match serde_json::from_str::<JsonRpcRequest>(trimmed) {
                Ok(req) => handler.handle_request(&req),
                Err(e) => Some(err_rpc(Value::Null, -32700, format!("parse error: {e}"))),
            };
            if let Some(r) = resp {
                let mut out = serde_json::to_string(&r).unwrap_or_default();
                out.push('\n');
                stdout.write_all(out.as_bytes()).await?;
                stdout.flush().await?;
            }
        }
        line.clear();
    }
    Ok(())
}

/// Loads or creates a 256-bit MCP bearer token saved with `0600` permissions on Unix.
pub fn load_or_create_mcp_token(data_dir: &Path) -> std::io::Result<(PathBuf, String)> {
    use rand::RngCore;
    std::fs::create_dir_all(data_dir)?;
    let token_path = data_dir.join("mcp-token");
    if let Ok(existing) = std::fs::read_to_string(&token_path) {
        let trimmed = existing.trim().to_string();
        if trimmed.len() >= 32 {
            return Ok((token_path, trimmed));
        }
    }
    let mut raw = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut raw);
    let token = hex::encode(raw);
    std::fs::write(&token_path, &token)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&token_path, std::fs::Permissions::from_mode(0o600));
    }
    Ok((token_path, token))
}

pub struct RunningMcpHttp {
    pub local_addr: SocketAddr,
    pub bearer_token: String,
    shutdown_tx: broadcast::Sender<()>,
}

impl RunningMcpHttp {
    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(());
    }
}

/// Spawns an authenticated loopback Streamable HTTP MCP server (`POST /mcp`).
pub async fn spawn_http_mcp_server(
    bind_addr: SocketAddr,
    bearer_token: String,
    handler: Arc<McpHandler>,
) -> std::io::Result<RunningMcpHttp> {
    if !bind_addr.ip().is_loopback() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "unisync-mcp HTTP mode must bind strictly to loopback (127.0.0.1 or ::1)",
        ));
    }
    let listener = TcpListener::bind(bind_addr).await?;
    let local_addr = listener.local_addr()?;
    let (shutdown_tx, _) = broadcast::channel(8);
    let tok_arc = Arc::new(bearer_token.clone());

    let mut stop = shutdown_tx.subscribe();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = stop.recv() => break,
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { continue; };
                    let h = handler.clone();
                    let t = tok_arc.clone();
                    tokio::spawn(async move {
                        let _ = handle_http_mcp_conn(stream, h, &t).await;
                    });
                }
            }
        }
    });

    Ok(RunningMcpHttp {
        local_addr,
        bearer_token,
        shutdown_tx,
    })
}

async fn handle_http_mcp_conn(
    mut stream: TcpStream,
    handler: Arc<McpHandler>,
    expected_token: &str,
) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p;
        }
        if buf.len() > 16 * 1024 {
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
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("/").to_string();

    let mut content_length = 0usize;
    let mut auth = String::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            if kl == "content-length" {
                content_length = v.trim().parse().unwrap_or(0);
            } else if kl == "authorization" {
                auth = v.trim().to_string();
            }
        }
    }

    // Strict constant-time Bearer token check
    let provided = auth.strip_prefix("Bearer ").unwrap_or("");
    let auth_ok: bool = provided.as_bytes().ct_eq(expected_token.as_bytes()).into();
    if !auth_ok {
        write_http(&mut stream, 401, "Unauthorized", r#"{"error":"unauthorized"}"#).await?;
        return Ok(());
    }

    if method != "POST" || path != "/mcp" {
        write_http(&mut stream, 404, "Not Found", r#"{"error":"POST /mcp expected"}"#).await?;
        return Ok(());
    }
    if content_length > 1024 * 1024 {
        write_http(&mut stream, 413, "Payload Too Large", r#"{"error":"body too large"}"#).await?;
        return Ok(());
    }

    let body_start = header_end + 4;
    while buf.len() - body_start < content_length {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = &buf[body_start..(body_start + content_length).min(buf.len())];

    let resp = match serde_json::from_slice::<JsonRpcRequest>(body) {
        Ok(req) => handler.handle_request(&req),
        Err(e) => Some(err_rpc(Value::Null, -32700, format!("parse error: {e}"))),
    };
    match resp {
        Some(r) => {
            let json = serde_json::to_string(&r).unwrap_or_default();
            write_http(&mut stream, 200, "OK", &json).await?;
        }
        None => {
            write_http(&mut stream, 202, "Accepted", "").await?;
        }
    }
    Ok(())
}

async fn write_http(
    stream: &mut TcpStream,
    code: u16,
    reason: &str,
    body: &str,
) -> std::io::Result<()> {
    let hdr = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(hdr.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn replication_mcp_persists_requested_audience_and_returns_promoted_id() {
        let identity = unisync_core::DeviceIdentity::generate();
        let device_id = identity.device_id();
        let storage = Storage::open_in_memory(identity.db_master_key()).unwrap();
        let circle = unisync_core::CircleManager::create(&identity, unisync_protocol::DeviceProfile {
            device_id,
            device_name: "MCP provider".into(),
            platform: unisync_protocol::PlatformKind::Headless,
            os_version: String::new(),
            app_version: String::new(),
            ed25519_pub: identity.ed25519_public_bytes(),
            x25519_pub: identity.x25519_public_bytes(),
            iroh_node_id: None,
            endpoints: Vec::new(),
        }).unwrap();
        storage.save_circle_snapshot(circle.snapshot()).unwrap();
        let handler = McpHandler { clock: storage.restored_clock(device_id).unwrap(), storage, device_id };
        let private = handler.tool_add_to_clipboard(&json!({ "text": "same" })).unwrap();
        let shared_args = json!({ "text": "same", "sync_to_circle": true });
        let shared = handler.tool_add_to_clipboard(&shared_args).unwrap();
        let duplicate = handler.tool_add_to_clipboard(&shared_args).unwrap();
        assert_ne!(private["id"], shared["id"]);
        assert_eq!(shared["id"], duplicate["id"]);
        let replay = handler.storage.items_newer_than(&[], 100).unwrap();
        assert_eq!(replay.len(), 1);
        assert_eq!(replay[0].id.to_string(), shared["id"].as_str().unwrap());
    }

    #[tokio::test]
    async fn authenticated_mcp_http_and_tools_roundtrip() {
        let dir = tempdir().unwrap();
        let handler = Arc::new(McpHandler::open(dir.path()).unwrap());
        let (_tok_path, token) = load_or_create_mcp_token(dir.path()).unwrap();

        let srv = spawn_http_mcp_server(([127, 0, 0, 1], 0).into(), token.clone(), handler)
            .await
            .unwrap();
        let url = format!("http://{}/mcp", srv.local_addr);
        let client = reqwest::Client::new();

        // 1. Unauthenticated request is rejected with 401
        let unauth = client
            .post(&url)
            .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status().as_u16(), 401);

        // 2. Authorized `add_to_clipboard` saves local-only by default
        let add_resp: JsonRpcResponse = client
            .post(&url)
            .bearer_auth(&token)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "add_to_clipboard",
                    "arguments": {
                        "text": "UniSync authenticated MCP snippet",
                        "tags": ["ai", "mcp"]
                    }
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let txt = add_resp.result.unwrap()["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string();
        let parsed: Value = serde_json::from_str(&txt).unwrap();
        assert_eq!(parsed["synced_to_circle"], false);

        // 3. Authorized `search_clipboard` finds it via FTS5!
        let search_resp: JsonRpcResponse = client
            .post(&url)
            .bearer_auth(&token)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "search_clipboard",
                    "arguments": { "query": "authenticated" }
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let search_txt = search_resp.result.unwrap()["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(search_txt.contains("UniSync authenticated MCP snippet"));

        srv.shutdown();
    }
}
