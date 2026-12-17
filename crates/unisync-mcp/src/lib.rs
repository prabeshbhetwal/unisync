//! Authenticated Model Context Protocol (MCP) server for UniSync.
//!
//! Security guarantees:
//! - Disabled by default; explicitly launched via `unisync-mcp --stdio` or `--http 127.0.0.1:PORT`.
//! - HTTP mode binds strictly to loopback, enforces loopback `Host` and `Origin` validation
//!   (DNS-rebinding and CSRF guard), and requires a 256-bit `Authorization: Bearer <token>`
//!   atomically created with `0600` permissions in `<data_dir>/mcp-token` (hashed constant-time compare).
//! - `add_to_clipboard` defaults to `sync_to_circle = false` (local-only) so AI agents
//!   never unexpectedly broadcast generated text to other devices unless explicitly opted in,
//!   and when `sync_to_circle = true`, routes live through `UniSyncEngine` (embedded) or
//!   `OwnerIpc` (standalone) so connected Circle peers receive updates immediately.

use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use subtle::ConstantTimeEq;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, Semaphore};
use tracing::warn;
use unisync_core::{
    BlobStore, ClipboardProbe, HlcClock, PlatformSecretVault, SearchFilter, Storage, UniSyncEngine,
};
use unisync_protocol::{PasteRecord, PasteRepresentation, PasteType};
use uuid::Uuid;

pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
const MAX_HTTP_BODY_BYTES: usize = 1024 * 1024;
const MAX_STDIO_LINE_BYTES: usize = 2 * 1024 * 1024;
const HTTP_READ_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_HTTP_CONNECTIONS: usize = 64;
const MAX_MCP_TAGS: usize = 32;
const MAX_MCP_TAG_BYTES: usize = 64;

#[derive(Debug, Deserialize)]
pub struct JsonRpcRequest {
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

struct StandaloneMcpBackend {
    storage: Storage,
    blob_store: Option<BlobStore>,
    clock: HlcClock,
    device_id: unisync_protocol::DeviceId,
    data_dir: Option<PathBuf>,
}

enum McpBackend {
    Embedded { engine: Arc<UniSyncEngine> },
    Standalone(Box<StandaloneMcpBackend>),
}

/// Core MCP handler backed either by a live `UniSyncEngine` (embedded in Desktop) or
/// standalone SQLCipher storage + `OwnerIpc` live broadcast forwarding.
pub struct McpHandler {
    backend: McpBackend,
}

impl McpHandler {
    /// Creates an MCP handler attached directly to the live running `UniSyncEngine`.
    /// Avoids opening a second SQLCipher connection and guarantees live Circle broadcasts
    /// whenever `add_to_clipboard` is invoked with `sync_to_circle = true`.
    pub fn with_engine(engine: Arc<UniSyncEngine>) -> Self {
        Self {
            backend: McpBackend::Embedded { engine },
        }
    }

    pub fn open(data_dir: &Path) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        std::fs::create_dir_all(data_dir)?;
        let vault = PlatformSecretVault::new(data_dir.join("identity.vault"));
        let identity = vault.load_or_create_identity()?;
        let device_id = identity.device_id();
        let storage = Storage::open(data_dir.join("unisync.db"), identity.db_master_key())?;
        let blob_store = BlobStore::new(data_dir.join("blobs"), *identity.blob_master_key())?;
        let clock = storage.restored_clock(device_id)?;
        Ok(Self {
            backend: McpBackend::Standalone(Box::new(StandaloneMcpBackend {
                storage,
                blob_store: Some(blob_store),
                clock,
                device_id,
                data_dir: Some(data_dir.to_path_buf()),
            })),
        })
    }

    fn storage(&self) -> &Storage {
        match &self.backend {
            McpBackend::Embedded { engine } => engine.storage(),
            McpBackend::Standalone(s) => &s.storage,
        }
    }

    fn blob_store(&self) -> Option<&BlobStore> {
        match &self.backend {
            McpBackend::Embedded { engine } => Some(engine.blob_store()),
            McpBackend::Standalone(s) => s.blob_store.as_ref(),
        }
    }

    fn device_id(&self) -> unisync_protocol::DeviceId {
        match &self.backend {
            McpBackend::Embedded { engine } => engine.device_id(),
            McpBackend::Standalone(s) => s.device_id,
        }
    }

    /// Synchronous JSON-RPC dispatcher (for unit tests and sync callers).
    pub fn handle_request(&self, req: &JsonRpcRequest) -> Option<JsonRpcResponse> {
        let id = req.id.clone()?;
        if req.jsonrpc != "2.0" {
            return Some(err_rpc(id, -32600, "invalid JSON-RPC version".into()));
        }
        let resp = match req.method.as_str() {
            "initialize" => ok_rpc(id, initialize_payload()),
            "ping" => ok_rpc(id, json!({})),
            "tools/list" => ok_rpc(id, json!({ "tools": tool_definitions() })),
            "tools/call" => self.handle_tool_call_sync(id, &req.params),
            other => err_rpc(id, -32601, format!("method not found: {other}")),
        };
        Some(resp)
    }

    /// Async JSON-RPC dispatcher used by HTTP and stdio servers: offloads SQLCipher queries
    /// to `spawn_blocking` and routes `add_to_clipboard(sync_to_circle=true)` through the live
    /// `UniSyncEngine` or running `OwnerIpc` daemon.
    pub async fn handle_request_async(
        self: &Arc<Self>,
        req: JsonRpcRequest,
    ) -> Option<JsonRpcResponse> {
        let id = req.id.clone()?;
        if req.jsonrpc != "2.0" {
            return Some(err_rpc(id, -32600, "invalid JSON-RPC version".into()));
        }
        let resp = match req.method.as_str() {
            "initialize" => ok_rpc(id, initialize_payload()),
            "ping" => ok_rpc(id, json!({})),
            "tools/list" => ok_rpc(id, json!({ "tools": tool_definitions() })),
            "tools/call" => self.handle_tool_call_async(id, req.params).await,
            other => err_rpc(id, -32601, format!("method not found: {other}")),
        };
        Some(resp)
    }

    fn handle_tool_call_sync(&self, id: Value, params: &Value) -> JsonRpcResponse {
        let Some(name) = params.get("name").and_then(|v| v.as_str()) else {
            return err_rpc(id, -32602, "missing tool name".into());
        };
        let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));

        let result = match name {
            "search_clipboard" => self.tool_search_clipboard(&args),
            "get_paste_item" => self.tool_get_paste_item(&args),
            "list_tags" => self.tool_list_tags(),
            "clipboard_stats" => self.tool_clipboard_stats(),
            "add_to_clipboard" => self.tool_add_to_clipboard_local(&args),
            other => Err(format!("unknown tool: {other}")),
        };

        wrap_tool_result(id, result)
    }

    async fn handle_tool_call_async(
        self: &Arc<Self>,
        id: Value,
        params: Value,
    ) -> JsonRpcResponse {
        let Some(name) = params.get("name").and_then(|v| v.as_str()).map(str::to_owned) else {
            return err_rpc(id, -32602, "missing tool name".into());
        };
        let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));

        if name == "add_to_clipboard" {
            let result = self.tool_add_to_clipboard_async(&args).await;
            return wrap_tool_result(id, result);
        }
        if name == "get_paste_item" {
            let result = self.tool_get_paste_item_async(&args).await;
            return wrap_tool_result(id, result);
        }

        let handler = self.clone();
        let result = tokio::task::spawn_blocking(move || match name.as_str() {
            "search_clipboard" => handler.tool_search_clipboard(&args),
            "list_tags" => handler.tool_list_tags(),
            "clipboard_stats" => handler.tool_clipboard_stats(),
            other => Err(format!("unknown tool: {other}")),
        })
        .await
        .unwrap_or_else(|e| Err(format!("internal task error: {e}")));

        wrap_tool_result(id, result)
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
            .storage()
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
        let id = parse_item_id(args)?;
        let mut rec = self
            .storage()
            .get_item(id)
            .map_err(|e| e.to_string())?
            .filter(|r| !r.is_deleted)
            .ok_or_else(|| "item not found".to_string())?;
        if let Some(store) = self.blob_store() {
            let _ = hydrate_record_from_blob_store(store, &mut rec);
        }
        Ok(format_paste_item_json(&rec))
    }

    async fn tool_get_paste_item_async(
        self: &Arc<Self>,
        args: &Value,
    ) -> Result<Value, String> {
        let id = parse_item_id(args)?;
        let handler = self.clone();
        let mut rec = tokio::task::spawn_blocking(move || {
            handler
                .storage()
                .get_item(id)
                .map_err(|e| e.to_string())?
                .filter(|r| !r.is_deleted)
                .ok_or_else(|| "item not found".to_string())
        })
        .await
        .map_err(|e| format!("internal task error: {e}"))??;

        match &self.backend {
            McpBackend::Embedded { engine } => {
                let item_id = rec.id;
                let origin = Some(rec.origin_device_id);
                for rep in &mut rec.representations {
                    if !is_hydratable_text_rep(rep.rep_type) {
                        continue;
                    }
                    let Some(bref) = rep.blob_ref.as_ref() else {
                        continue;
                    };
                    if bref.total_size_bytes > unisync_protocol::DEFAULT_MAX_INLINE_BYTES as u64 {
                        continue;
                    }
                    match engine.load_representation_bytes(item_id, rep, origin).await {
                        Ok(bytes) => rep.inline_data = Some(bytes),
                        Err(err) => {
                            warn!(
                                item_id = %item_id,
                                rep_type = ?rep.rep_type,
                                "failed hydrating spilled MCP representation: {err}"
                            );
                        }
                    }
                }
            }
            McpBackend::Standalone(standalone) => {
                let missing_remote = if let Some(store) = standalone.blob_store.clone() {
                    let (hydrated_rec, any_missing) = tokio::task::spawn_blocking(move || {
                        let any_missing = hydrate_record_from_blob_store(&store, &mut rec);
                        (rec, any_missing)
                    })
                    .await
                    .map_err(|e| format!("internal task error: {e}"))?;
                    rec = hydrated_rec;
                    any_missing
                } else {
                    rec.representations.iter().any(|rep| {
                        is_hydratable_text_rep(rep.rep_type)
                            && rep.blob_ref.as_ref().is_some_and(|b| {
                                b.total_size_bytes <= unisync_protocol::DEFAULT_MAX_INLINE_BYTES as u64
                            })
                    })
                };

                if missing_remote {
                    if let Some(dir) = standalone
                        .data_dir
                        .as_deref()
                        .filter(|d| d.join("cli-endpoint.json").is_file())
                    {
                        if let Ok(resp) = unisync_cli::transact(
                            dir,
                            unisync_cli::IpcRequest::GetPaste {
                                id: Some(rec.id.to_string()),
                            },
                        )
                        .await
                        {
                            if resp.ok {
                                apply_ipc_hydrated_fields(&mut rec, &resp.data);
                            }
                        }
                    }
                }
            }
        }

        Ok(format_paste_item_json(&rec))
    }

    fn tool_list_tags(&self) -> Result<Value, String> {
        let items = self.storage().all_visible_items().map_err(|e| e.to_string())?;
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for item in items {
            for tag in item.tags {
                *counts.entry(tag).or_insert(0) += 1;
            }
        }
        Ok(json!({ "tags": counts }))
    }

    fn tool_clipboard_stats(&self) -> Result<Value, String> {
        let items = self.storage().all_visible_items().map_err(|e| e.to_string())?;
        let total_items = items.len();
        let pinned_items = items.iter().filter(|i| i.is_pinned).count();
        let total_bytes: u64 = items.iter().map(|i| i.total_size_bytes).sum();
        let circle = self.storage().load_circle_snapshot().ok().flatten();
        Ok(json!({
            "device_id": self.device_id().to_hex(),
            "total_items": total_items,
            "pinned_items": pinned_items,
            "total_size_bytes": total_bytes,
            "circle_members": circle.map(|c| c.latest_epoch.body.members.len()).unwrap_or(1),
        }))
    }

    async fn tool_add_to_clipboard_async(self: &Arc<Self>, args: &Value) -> Result<Value, String> {
        let (text, tags, sync_to_circle) = parse_add_args(args)?;
        let size = text.len() as u64;

        match &self.backend {
            McpBackend::Embedded { engine } if sync_to_circle => {
                let probe = ClipboardProbe {
                    source_app_id: Some("org.unisync.mcp".into()),
                    source_app_name: Some("unisync-mcp".into()),
                    ..Default::default()
                };
                match engine
                    .capture_local_text(text, None, None, &probe)
                    .await
                    .map_err(|e| e.to_string())?
                {
                    Some(rec) => {
                        if !tags.is_empty() {
                            let _ = engine.set_tags(rec.id, tags).await;
                        }
                        Ok(json!({
                            "id": rec.id.to_string(),
                            "synced_to_circle": true,
                            "size_bytes": size,
                        }))
                    }
                    None => Err("clipboard item was suppressed by policy".into()),
                }
            }
            McpBackend::Standalone(s)
                if sync_to_circle
                    && s.data_dir
                        .as_deref()
                        .is_some_and(|dir| dir.join("cli-endpoint.json").is_file()) =>
            {
                let dir = s.data_dir.as_deref().expect("checked above");
                let resp = unisync_cli::transact(
                    dir,
                    unisync_cli::IpcRequest::AddClipboardText {
                        text,
                        tags,
                        sync_to_circle: true,
                    },
                )
                .await
                .map_err(|code| format!("failed forwarding sync to running UniSync owner (exit {code})"))?;
                if resp.ok {
                    Ok(resp.data)
                } else {
                    Err(resp.error.unwrap_or_else(|| "owner IPC rejected write".into()))
                }
            }
            _ => {
                let handler = self.clone();
                let args_owned = args.clone();
                tokio::task::spawn_blocking(move || handler.tool_add_to_clipboard_local(&args_owned))
                    .await
                    .unwrap_or_else(|e| Err(format!("internal task error: {e}")))
            }
        }
    }

    fn tool_add_to_clipboard_local(&self, args: &Value) -> Result<Value, String> {
        let (text, tags, sync_to_circle) = parse_add_args(args)?;
        let bytes = text.into_bytes();
        let size = bytes.len() as u64;
        let hash = *blake3::hash(&bytes).as_bytes();
        let device_id = self.device_id();
        let hlc = match &self.backend {
            McpBackend::Embedded { engine } => engine
                .storage()
                .restored_clock(device_id)
                .map_err(|e| e.to_string())?
                .tick(),
            McpBackend::Standalone(s) => s.clock.tick(),
        };
        let rec = PasteRecord {
            id: Uuid::now_v7(),
            origin_device_id: device_id,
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
            relay_seen: vec![device_id],
            otp_info: None,
        };

        let scope = if sync_to_circle {
            unisync_protocol::SharingScope::Circle
        } else {
            unisync_protocol::SharingScope::Local
        };
        let saved = match self
            .storage()
            .insert_scoped_paste(&rec, &[], true, scope)
            .map_err(|e| e.to_string())?
        {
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

fn parse_item_id(args: &Value) -> Result<Uuid, String> {
    let id_str = args
        .get("item_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing item_id".to_string())?;
    Uuid::parse_str(id_str).map_err(|e| e.to_string())
}

fn is_hydratable_text_rep(rep_type: PasteType) -> bool {
    matches!(
        rep_type,
        PasteType::Text | PasteType::Url | PasteType::Color | PasteType::Html | PasteType::Rtf
    )
}

/// Hydrates any locally-stored spilled text/HTML/RTF representations from `BlobStore`.
/// Returns `true` if at least one spilled text representation was not present locally.
fn hydrate_record_from_blob_store(store: &BlobStore, rec: &mut PasteRecord) -> bool {
    let mut any_missing = false;
    for rep in &mut rec.representations {
        if !is_hydratable_text_rep(rep.rep_type) {
            continue;
        }
        let Some(bref) = rep.blob_ref.as_ref() else {
            continue;
        };
        if bref.total_size_bytes > unisync_protocol::DEFAULT_MAX_INLINE_BYTES as u64 {
            continue;
        }
        match store.get_bytes(&bref.blob_hash) {
            Ok(bytes) => rep.inline_data = Some(bytes),
            Err(_) => any_missing = true,
        }
    }
    any_missing
}

fn apply_ipc_hydrated_fields(rec: &mut PasteRecord, data: &Value) {
    if let Some(text) = data.get("text").and_then(|v| v.as_str()) {
        if let Some(rep) = rec.representations.iter_mut().find(|r| {
            matches!(
                r.rep_type,
                PasteType::Text | PasteType::Url | PasteType::Color
            )
        }) {
            rep.inline_data = Some(text.as_bytes().to_vec());
        }
    }
    if let Some(html) = data.get("html").and_then(|v| v.as_str()) {
        if let Some(rep) = rec
            .representations
            .iter_mut()
            .find(|r| r.rep_type == PasteType::Html)
        {
            rep.inline_data = Some(html.as_bytes().to_vec());
        }
    }
    if let Some(rtf) = data.get("rtf").and_then(|v| v.as_str()) {
        if let Some(rep) = rec
            .representations
            .iter_mut()
            .find(|r| r.rep_type == PasteType::Rtf)
        {
            rep.inline_data = Some(rtf.as_bytes().to_vec());
        }
    }
}

fn format_paste_item_json(rec: &PasteRecord) -> Value {
    let html = rec
        .representations
        .iter()
        .find(|r| r.rep_type == PasteType::Html)
        .and_then(|r| r.inline_data.as_ref())
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(|s| s.to_string());
    let rtf = rec
        .representations
        .iter()
        .find(|r| r.rep_type == PasteType::Rtf)
        .and_then(|r| r.inline_data.as_ref())
        .map(|b| String::from_utf8_lossy(b).into_owned());
    json!({
        "id": rec.id.to_string(),
        "primary_type": format!("{:?}", rec.primary_type),
        "text": rec.plain_text_preview(),
        "html": html,
        "rtf": rtf,
        "pinned": rec.is_pinned,
        "tags": rec.tags,
        "ocr_text": rec.ocr_text,
        "source_app": rec.source_app_name,
        "is_code_snippet": rec.is_code_snippet,
        "code_language": rec.code_language,
        "size_bytes": rec.total_size_bytes,
        "created_ms": rec.created_hlc.physical_ms,
        "updated_ms": rec.updated_hlc.physical_ms,
    })
}

fn parse_add_args(args: &Value) -> Result<(String, Vec<String>, bool), String> {
    let text = args
        .get("text")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing text".to_string())?;
    if text.trim().is_empty() {
        return Err("text must not be empty".into());
    }
    if text.len() > unisync_protocol::DEFAULT_MAX_INLINE_BYTES {
        return Err("clipboard text payload exceeds limit".into());
    }

    let mut tags = Vec::new();
    if let Some(raw_tags) = args.get("tags") {
        let arr = raw_tags
            .as_array()
            .ok_or_else(|| "tags must be an array of strings".to_string())?;
        if arr.len() > MAX_MCP_TAGS {
            return Err(format!("too many tags (max {MAX_MCP_TAGS})"));
        }
        for item in arr {
            let tag = item
                .as_str()
                .ok_or_else(|| "each tag must be a string".to_string())?
                .trim();
            if tag.is_empty() || tag.len() > MAX_MCP_TAG_BYTES || tag.chars().any(|c| c.is_control()) {
                return Err(format!(
                    "each tag must be 1..={MAX_MCP_TAG_BYTES} non-control characters"
                ));
            }
            tags.push(tag.to_string());
        }
    }

    // Default: local-only (`sync_to_circle = false`) so AI agent writes stay private unless requested
    let sync_to_circle = args
        .get("sync_to_circle")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    Ok((text.to_string(), tags, sync_to_circle))
}

fn initialize_payload() -> Value {
    json!({
        "protocolVersion": MCP_PROTOCOL_VERSION,
        "capabilities": { "tools": {} },
        "serverInfo": {
            "name": "unisync-mcp",
            "version": env!("CARGO_PKG_VERSION"),
        }
    })
}

fn wrap_tool_result(id: Value, result: Result<Value, String>) -> JsonRpcResponse {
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

/// Runs bounded newline-delimited JSON-RPC 2.0 MCP over `stdin`/`stdout`.
pub async fn run_stdio_server(handler: Arc<McpHandler>) -> std::io::Result<()> {
    let mut reader = BufReader::new(tokio::io::stdin());
    let mut stdout = tokio::io::stdout();
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let mut limited = (&mut reader).take((MAX_STDIO_LINE_BYTES as u64).saturating_add(1));
        let n = limited.read_until(b'\n', &mut buf).await?;
        if n == 0 {
            break;
        }
        let resp = if buf.len() > MAX_STDIO_LINE_BYTES {
            // Drain remainder of oversized line in O(1) RAM so framing stays aligned
            if !buf.ends_with(b"\n") {
                drain_until_newline(&mut reader).await?;
            }
            Some(err_rpc(
                Value::Null,
                -32600,
                "JSON-RPC request line exceeds 2 MiB limit".into(),
            ))
        } else {
            match std::str::from_utf8(&buf) {
                Ok(line) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        match serde_json::from_str::<JsonRpcRequest>(trimmed) {
                            Ok(req) => handler.handle_request_async(req).await,
                            Err(e) => {
                                Some(err_rpc(Value::Null, -32700, format!("parse error: {e}")))
                            }
                        }
                    }
                }
                Err(_) => Some(err_rpc(
                    Value::Null,
                    -32700,
                    "invalid UTF-8 in JSON-RPC request".into(),
                )),
            }
        };

        if let Some(r) = resp {
            let mut out = serde_json::to_string(&r).unwrap_or_default();
            out.push('\n');
            stdout.write_all(out.as_bytes()).await?;
            stdout.flush().await?;
        }
    }
    Ok(())
}

async fn drain_until_newline<R: tokio::io::AsyncBufRead + Unpin>(reader: &mut R) -> std::io::Result<()> {
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(());
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            reader.consume(pos + 1);
            return Ok(());
        }
        let len = available.len();
        reader.consume(len);
    }
}

/// Loads or atomically creates a 256-bit MCP bearer token saved with `0600` permissions on Unix.
pub fn load_or_create_mcp_token(data_dir: &Path) -> std::io::Result<(PathBuf, String)> {
    std::fs::create_dir_all(data_dir)?;
    let token_path = data_dir.join("mcp-token");
    if let Ok(existing) = std::fs::read_to_string(&token_path) {
        let trimmed = existing.trim().to_string();
        if trimmed.len() >= 32 {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&token_path, std::fs::Permissions::from_mode(0o600))?;
            }
            return Ok((token_path, trimmed));
        }
    }
    let mut raw = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut raw);
    let token = hex::encode(raw);

    let mut nonce = [0u8; 8];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let tmp_path = data_dir.join(format!(
        ".mcp-token.{}.{}.tmp",
        std::process::id(),
        hex::encode(nonce)
    ));

    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let write_res = (|| -> std::io::Result<()> {
        let mut f = opts.open(&tmp_path)?;
        f.write_all(token.as_bytes())?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = std::fs::rename(&tmp_path, &token_path) {
        if token_path.exists() {
            #[cfg(windows)]
            {
                let _ = std::fs::remove_file(&token_path);
                std::fs::rename(&tmp_path, &token_path).inspect_err(|_| {
                    let _ = std::fs::remove_file(&tmp_path);
                })?;
            }
            #[cfg(not(windows))]
            {
                let _ = std::fs::remove_file(&tmp_path);
                return Err(err);
            }
        } else {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }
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
    if bearer_token.trim().is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "unisync-mcp bearer token must not be empty",
        ));
    }
    let listener = TcpListener::bind(bind_addr).await?;
    let local_addr = listener.local_addr()?;
    let (shutdown_tx, _) = broadcast::channel(8);
    let expected_hash = *blake3::hash(bearer_token.as_bytes()).as_bytes();
    let conn_limit = Arc::new(Semaphore::new(MAX_HTTP_CONNECTIONS));

    let mut stop = shutdown_tx.subscribe();
    tokio::spawn(async move {
        loop {
            let permit = tokio::select! {
                _ = stop.recv() => break,
                p = conn_limit.clone().acquire_owned() => match p {
                    Ok(p) => p,
                    Err(_) => break,
                }
            };
            tokio::select! {
                _ = stop.recv() => break,
                accepted = listener.accept() => {
                    let stream = match accepted {
                        Ok((stream, _)) => stream,
                        Err(err) => {
                            warn!("unisync-mcp HTTP accept error: {err}");
                            drop(permit);
                            tokio::time::sleep(Duration::from_millis(50)).await;
                            continue;
                        }
                    };
                    let h = handler.clone();
                    tokio::spawn(async move {
                        let _permit = permit;
                        let _ = handle_http_mcp_conn(stream, h, expected_hash, local_addr.port()).await;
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

fn is_valid_loopback_host(host: &str, expected_port: u16) -> bool {
    let lower = host.trim().to_ascii_lowercase();
    let (hostname, port_opt) = if let Some(after_bracket) = lower.strip_prefix('[') {
        let Some((ip, rest)) = after_bracket.split_once(']') else {
            return false;
        };
        if ip != "::1" {
            return false;
        }
        let port = if rest.is_empty() {
            None
        } else if let Some(p) = rest.strip_prefix(':') {
            Some(p)
        } else {
            return false;
        };
        (ip, port)
    } else if let Some((h, p)) = lower.rsplit_once(':') {
        (h, Some(p))
    } else {
        (lower.as_str(), None)
    };

    if !matches!(hostname, "127.0.0.1" | "localhost" | "::1") {
        return false;
    }
    match port_opt {
        None => true,
        Some(p) => p.parse::<u16>().ok() == Some(expected_port),
    }
}

fn is_valid_loopback_origin(origin: &str) -> bool {
    let lower = origin.trim().to_ascii_lowercase();
    let Some(rest) = lower
        .strip_prefix("http://")
        .or_else(|| lower.strip_prefix("https://"))
    else {
        return false;
    };
    if rest.contains('/') || rest.contains('?') || rest.contains('#') || rest.contains('@') {
        return false;
    }
    let (host, port_opt) = if let Some(after_bracket) = rest.strip_prefix('[') {
        let Some((ip, tail)) = after_bracket.split_once(']') else {
            return false;
        };
        if ip != "::1" {
            return false;
        }
        let port = if tail.is_empty() {
            None
        } else if let Some(p) = tail.strip_prefix(':') {
            Some(p)
        } else {
            return false;
        };
        (ip, port)
    } else if let Some((h, p)) = rest.rsplit_once(':') {
        (h, Some(p))
    } else {
        (rest, None)
    };
    if !matches!(host, "127.0.0.1" | "localhost" | "::1") {
        return false;
    }
    match port_opt {
        None => true,
        Some(p) => p.parse::<u16>().is_ok_and(|port| port > 0),
    }
}

async fn handle_http_mcp_conn(
    mut stream: TcpStream,
    handler: Arc<McpHandler>,
    expected_token_hash: [u8; 32],
    listen_port: u16,
) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let header_end = match tokio::time::timeout(HTTP_READ_TIMEOUT, async {
        loop {
            if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                return Ok(Some(p));
            }
            if buf.len() > MAX_HTTP_HEADER_BYTES {
                return Ok(None);
            }
            let n = stream.read(&mut chunk).await?;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "EOF before headers",
                ));
            }
            buf.extend_from_slice(&chunk[..n]);
        }
    })
    .await
    {
        Ok(Ok(Some(pos))) => pos,
        Ok(Ok(None)) => {
            write_http(
                &mut stream,
                431,
                "Request Header Fields Too Large",
                r#"{"error":"headers too large"}"#,
            )
            .await?;
            return Ok(());
        }
        Ok(Err(_)) | Err(_) => return Ok(()),
    };

    let header_str = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = header_str.split("\r\n");
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("/").to_string();

    let mut content_length: Option<usize> = None;
    let mut has_transfer_encoding = false;
    let mut auth_header: Option<String> = None;
    let mut host_header: Option<String> = None;
    let mut origin_header: Option<String> = None;

    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if kl == "content-length" {
                if content_length.is_some() {
                    write_http(
                        &mut stream,
                        400,
                        "Bad Request",
                        r#"{"error":"duplicate Content-Length"}"#,
                    )
                    .await?;
                    return Ok(());
                }
                match val.parse::<usize>() {
                    Ok(n) => content_length = Some(n),
                    Err(_) => {
                        write_http(
                            &mut stream,
                            400,
                            "Bad Request",
                            r#"{"error":"invalid Content-Length"}"#,
                        )
                        .await?;
                        return Ok(());
                    }
                }
            } else if kl == "transfer-encoding" {
                has_transfer_encoding = true;
            } else if kl == "authorization" {
                if auth_header.is_some() {
                    write_http(
                        &mut stream,
                        400,
                        "Bad Request",
                        r#"{"error":"duplicate Authorization"}"#,
                    )
                    .await?;
                    return Ok(());
                }
                auth_header = Some(val.to_string());
            } else if kl == "host" {
                if host_header.is_some() {
                    write_http(
                        &mut stream,
                        400,
                        "Bad Request",
                        r#"{"error":"duplicate Host"}"#,
                    )
                    .await?;
                    return Ok(());
                }
                host_header = Some(val.to_string());
            } else if kl == "origin" {
                if origin_header.is_some() {
                    write_http(
                        &mut stream,
                        400,
                        "Bad Request",
                        r#"{"error":"duplicate Origin"}"#,
                    )
                    .await?;
                    return Ok(());
                }
                origin_header = Some(val.to_string());
            }
        }
    }

    if has_transfer_encoding {
        write_http(
            &mut stream,
            400,
            "Bad Request",
            r#"{"error":"Transfer-Encoding is not supported"}"#,
        )
        .await?;
        return Ok(());
    }

    // Strict DNS-rebinding protection: require loopback Host header.
    match host_header.as_deref() {
        Some(h) if is_valid_loopback_host(h, listen_port) => {}
        _ => {
            write_http(
                &mut stream,
                403,
                "Forbidden",
                r#"{"error":"invalid Host header"}"#,
            )
            .await?;
            return Ok(());
        }
    }

    // Strict CSRF protection: if Origin is present, it must be loopback.
    if let Some(origin) = origin_header.as_deref() {
        if !is_valid_loopback_origin(origin) {
            write_http(
                &mut stream,
                403,
                "Forbidden",
                r#"{"error":"untrusted Origin"}"#,
            )
            .await?;
            return Ok(());
        }
    }

    // Strict hashed constant-time Bearer token check BEFORE reading body
    let provided = auth_header
        .as_deref()
        .and_then(|h| h.strip_prefix("Bearer "))
        .unwrap_or("");
    let provided_hash = blake3::hash(provided.as_bytes());
    let auth_ok: bool = provided_hash.as_bytes().ct_eq(&expected_token_hash).into();
    if !auth_ok {
        write_http(&mut stream, 401, "Unauthorized", r#"{"error":"unauthorized"}"#).await?;
        return Ok(());
    }

    if method != "POST" || path != "/mcp" {
        write_http(&mut stream, 404, "Not Found", r#"{"error":"POST /mcp expected"}"#).await?;
        return Ok(());
    }

    let content_length = content_length.unwrap_or(0);
    if content_length > MAX_HTTP_BODY_BYTES {
        write_http(
            &mut stream,
            413,
            "Payload Too Large",
            r#"{"error":"body too large"}"#,
        )
        .await?;
        return Ok(());
    }

    let body_start = header_end + 4;
    let body_res = tokio::time::timeout(HTTP_READ_TIMEOUT, async {
        while buf.len() - body_start < content_length {
            let remaining = content_length - (buf.len() - body_start);
            let to_read = remaining.min(chunk.len());
            let n = stream.read(&mut chunk[..to_read]).await?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        Ok::<(), std::io::Error>(())
    })
    .await;

    match body_res {
        Ok(Ok(())) => {}
        Ok(Err(_)) | Err(_) => return Ok(()),
    }

    if buf.len() - body_start < content_length {
        write_http(
            &mut stream,
            400,
            "Bad Request",
            r#"{"error":"incomplete request body"}"#,
        )
        .await?;
        return Ok(());
    }

    let body = &buf[body_start..body_start + content_length];
    let resp = match serde_json::from_slice::<JsonRpcRequest>(body) {
        Ok(req) => handler.handle_request_async(req).await,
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
    stream.flush().await?;
    let _ = stream.shutdown().await;
    Ok(())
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
        let circle = unisync_core::CircleManager::create(
            &identity,
            unisync_protocol::DeviceProfile {
                device_id,
                device_name: "MCP provider".into(),
                platform: unisync_protocol::PlatformKind::Headless,
                os_version: String::new(),
                app_version: String::new(),
                ed25519_pub: identity.ed25519_public_bytes(),
                x25519_pub: identity.x25519_public_bytes(),
                iroh_node_id: None,
                endpoints: Vec::new(),
                allowed_spaces: unisync_protocol::SPACE_MASK_DUAL,
            },
        )
        .unwrap();
        storage.save_circle_snapshot(circle.snapshot()).unwrap();
        let clock = storage.restored_clock(device_id).unwrap();
        let handler = McpHandler {
            backend: McpBackend::Standalone(Box::new(StandaloneMcpBackend {
                storage,
                blob_store: None,
                clock,
                device_id,
                data_dir: None,
            })),
        };
        let private = handler
            .tool_add_to_clipboard_local(&json!({ "text": "same" }))
            .unwrap();
        let shared_args = json!({ "text": "same", "sync_to_circle": true });
        let shared = handler.tool_add_to_clipboard_local(&shared_args).unwrap();
        let duplicate = handler.tool_add_to_clipboard_local(&shared_args).unwrap();
        assert_ne!(private["id"], shared["id"]);
        assert_eq!(shared["id"], duplicate["id"]);
        let replay = handler.storage().items_newer_than(&[], 100).unwrap();
        assert_eq!(replay.len(), 1);
        assert_eq!(replay[0].id.to_string(), shared["id"].as_str().unwrap());

        // Validation guards: empty text & excessive tags rejected
        assert!(handler
            .tool_add_to_clipboard_local(&json!({ "text": "   " }))
            .is_err());
        let too_many_tags: Vec<String> = (0..40).map(|i| format!("t{i}")).collect();
        assert!(handler
            .tool_add_to_clipboard_local(&json!({ "text": "ok", "tags": too_many_tags }))
            .is_err());
    }

    #[tokio::test]
    async fn authenticated_mcp_http_dns_rebinding_csrf_and_tools_roundtrip() {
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

        // 2. DNS-rebinding Host header rejected with 403
        let mut raw_host = TcpStream::connect(srv.local_addr).await.unwrap();
        raw_host
            .write_all(
                format!(
                    "POST /mcp HTTP/1.1\r\nHost: attacker.example\r\nAuthorization: Bearer {token}\r\nContent-Length: 2\r\n\r\n{{}}"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut host_resp = Vec::new();
        raw_host.read_to_end(&mut host_resp).await.unwrap();
        assert!(
            String::from_utf8_lossy(&host_resp).starts_with("HTTP/1.1 403 Forbidden"),
            "expected 403 for non-loopback Host"
        );

        // 3. Cross-origin browser CSRF Origin header & malformed Origin port rejected with 403
        assert!(is_valid_loopback_origin("http://localhost:14130"));
        assert!(is_valid_loopback_origin("http://[::1]:14130"));
        assert!(!is_valid_loopback_origin("http://localhost:notaport"));
        assert!(!is_valid_loopback_origin("http://[::1]:garbage"));
        assert!(!is_valid_loopback_origin("http://127.0.0.1:0"));

        let csrf = client
            .post(&url)
            .bearer_auth(&token)
            .header("Origin", "https://evil.example")
            .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
            .send()
            .await
            .unwrap();
        assert_eq!(csrf.status().as_u16(), 403);

        // 3b. Duplicate Host header rejected with 400
        let mut dup_host = TcpStream::connect(srv.local_addr).await.unwrap();
        dup_host
            .write_all(
                format!(
                    "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {token}\r\nContent-Length: 2\r\n\r\n{{}}",
                    srv.local_addr.port(),
                    srv.local_addr.port(),
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut dup_resp = Vec::new();
        dup_host.read_to_end(&mut dup_resp).await.unwrap();
        assert!(
            String::from_utf8_lossy(&dup_resp).starts_with("HTTP/1.1 400 Bad Request"),
            "expected 400 for duplicate Host"
        );

        // 4. Authorized `add_to_clipboard` saves local-only by default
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

        // 5. Authorized `search_clipboard` finds it via FTS5!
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

    #[tokio::test]
    async fn get_paste_item_hydrates_spilled_text_html_and_rtf_in_embedded_and_standalone_modes() {
        let dir = tempdir().unwrap();
        let mut cfg = unisync_core::EngineConfig::default_for(
            dir.path().to_path_buf(),
            "MCP-Spill".into(),
            unisync_protocol::PlatformKind::Windows,
        );
        cfg.bind_addr = ([127, 0, 0, 1], 0).into();
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        let engine = UniSyncEngine::start(cfg).await.expect("engine");

        let large_text = format!("MCP-TEXT-{}-END", "t".repeat(85 * 1024));
        let large_html = format!("<div>MCP-HTML-{}-END</div>", "h".repeat(70 * 1024));
        let large_rtf = format!(r"{{\rtf1 MCP-RTF-{}-END}}", "r".repeat(70 * 1024));
        let saved = engine
            .capture_local_text(
                large_text.clone(),
                Some(large_html.clone()),
                Some(large_rtf.clone().into_bytes()),
                &ClipboardProbe::default(),
            )
            .await
            .expect("capture spilled")
            .expect("saved");

        // Embedded MCP handler (async + sync)
        let embedded = Arc::new(McpHandler::with_engine(engine.clone()));
        let req_json = json!({
            "name": "get_paste_item",
            "arguments": { "item_id": saved.id.to_string() }
        });
        let emb_async = embedded
            .handle_request_async(JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: "tools/call".into(),
                params: req_json.clone(),
            })
            .await
            .unwrap();
        let emb_body: Value =
            serde_json::from_str(emb_async.result.unwrap()["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(emb_body["text"].as_str(), Some(large_text.as_str()));
        assert_eq!(emb_body["html"].as_str(), Some(large_html.as_str()));
        assert_eq!(emb_body["rtf"].as_str(), Some(large_rtf.as_str()));

        let emb_sync = embedded
            .tool_get_paste_item(&json!({ "item_id": saved.id.to_string() }))
            .unwrap();
        assert_eq!(emb_sync["text"].as_str(), Some(large_text.as_str()));
        assert_eq!(emb_sync["html"].as_str(), Some(large_html.as_str()));
        assert_eq!(emb_sync["rtf"].as_str(), Some(large_rtf.as_str()));

        // Standalone MCP handler reading encrypted SQLCipher + BlobStore directly
        let standalone = Arc::new(McpHandler::open(dir.path()).unwrap());
        let st_async = standalone
            .handle_request_async(JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(2)),
                method: "tools/call".into(),
                params: req_json,
            })
            .await
            .unwrap();
        let st_body: Value =
            serde_json::from_str(st_async.result.unwrap()["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(st_body["text"].as_str(), Some(large_text.as_str()));
        assert_eq!(st_body["html"].as_str(), Some(large_html.as_str()));
        assert_eq!(st_body["rtf"].as_str(), Some(large_rtf.as_str()));

        engine.shutdown();
    }
}
