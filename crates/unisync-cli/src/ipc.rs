//! Authenticated local IPC shared by the headless daemon and the desktop owner.
//!
//! One process holds the data-directory lock and the engine. It publishes
//! `<data_dir>/cli-endpoint.json` (`0600` atomically on Unix, owner-only DACL on Windows)
//! and serves the CLI and MCP control surface with bounded reads, timeouts, concurrency
//! caps, and constant-time hashed bearer authentication.

use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use subtle::ConstantTimeEq;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;
use tracing::warn;
use unisync_core::{
    classify_smart_lens, detect_entities, ClipboardProbe, OtpCaptureInput, OtpConfig, SearchFilter,
    UniSyncEngine,
};
use unisync_presence::{
    assemble_presence, format_socket, DiagnosticsView, DiscoveredView, MemberView,
};
use unisync_protocol::{DeviceId, DeviceProfile, PairingMode, PasteRecord, PasteType, SmartLens};
use uuid::Uuid;

/// Hard cap on a single incoming IPC request line (8 MiB).
const MAX_IPC_REQUEST_BYTES: usize = 8 * 1024 * 1024;
/// Maximum time allowed for an IPC client to send its request line.
const IPC_READ_TIMEOUT: Duration = Duration::from_secs(15);
/// Maximum concurrent local IPC connections served simultaneously.
const MAX_IPC_CONNECTIONS: usize = 64;

/// Persisted inside `<data_dir>/cli-endpoint.json` (`0600` on Unix, owner-only ACL on Windows)
/// so only the owning OS user can authenticate against the running daemon.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CliEndpointFile {
    pid: u32,
    addr: String,
    bearer_token: String,
    api_version: u32,
}

#[derive(Debug, Serialize, Deserialize)]
struct IpcEnvelope {
    token: String,
    req: IpcRequest,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum IpcRequest {
    Status,
    History {
        query: Option<String>,
        #[serde(default)]
        smart_lens: Option<String>,
        pinned_only: bool,
        limit: u32,
    },
    CopyText {
        text: String,
    },
    /// Used by standalone MCP clients to add text (with optional tags and live Circle broadcast).
    AddClipboardText {
        text: String,
        #[serde(default)]
        tags: Vec<String>,
        #[serde(default)]
        sync_to_circle: bool,
    },
    CopyFiles {
        paths: Vec<PathBuf>,
    },
    GetPaste {
        id: Option<String>,
    },
    PullBlob {
        item_id: String,
        out_path: PathBuf,
    },
    Delete {
        item_id: String,
        local_only: bool,
    },
    Restore {
        item_id: String,
    },
    Pin {
        item_id: String,
        pinned: bool,
    },
    Tag {
        item_id: String,
        tags: Vec<String>,
    },
    ActiveOtps,
    CaptureOtp {
        input: OtpCaptureInput,
    },
    ConsumeOtp {
        item_id: String,
        #[serde(default)]
        burn: bool,
    },
    DismissOtp {
        item_id: String,
        #[serde(default)]
        suppress_sender: bool,
    },
    GetOtpConfig,
    SetOtpConfig {
        config: OtpConfig,
    },
    SmartLensCounts,
    PairShowPin {
        ttl: u64,
    },
    PairShowQr {
        ttl: u64,
    },
    PairWithPin {
        addr: String,
        pin: String,
    },
    PairWithQr {
        uri: String,
    },
    Revoke {
        device_id: String,
        reason: String,
    },
    ExportBackup {
        path: PathBuf,
        passphrase: String,
    },
    ImportBackup {
        path: PathBuf,
        passphrase: String,
    },
    SendFiles {
        peer: String,
        paths: Vec<PathBuf>,
        note: Option<String>,
    },
    ListTransfers,
    AcceptTransfer {
        transfer_id: String,
        dir: Option<PathBuf>,
    },
    DeclineTransfer {
        transfer_id: String,
        reason: Option<String>,
    },
    CancelTransfer {
        transfer_id: String,
        reason: Option<String>,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub struct IpcResponse {
    pub ok: bool,
    pub data: serde_json::Value,
    pub error: Option<String>,
}

pub(crate) fn endpoint_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("cli-endpoint.json")
}

async fn read_bounded_line(
    read_half: tokio::net::tcp::OwnedReadHalf,
    max_bytes: usize,
) -> Result<Option<String>, &'static str> {
    let mut limited = BufReader::new(read_half.take((max_bytes as u64).saturating_add(1)));
    let mut buf = Vec::new();
    match tokio::time::timeout(IPC_READ_TIMEOUT, limited.read_until(b'\n', &mut buf)).await {
        Ok(Ok(0)) => Ok(None),
        Ok(Ok(_)) => {
            if buf.len() > max_bytes {
                return Err("IPC request exceeds maximum allowed size");
            }
            String::from_utf8(buf)
                .map(Some)
                .map_err(|_| "IPC request must be valid UTF-8")
        }
        Ok(Err(_)) => Err("IPC read failed"),
        Err(_) => Err("IPC request timed out"),
    }
}

async fn handle_ipc_client(
    stream: TcpStream,
    engine: Arc<UniSyncEngine>,
    expected_token_hash: [u8; 32],
) {
    let (read_half, mut write_half) = stream.into_split();
    let line = match read_bounded_line(read_half, MAX_IPC_REQUEST_BYTES).await {
        Ok(Some(l)) if !l.trim().is_empty() => l,
        Ok(_) => return,
        Err(msg) => {
            let _ = write_ipc_resp(&mut write_half, err_resp(msg)).await;
            return;
        }
    };

    let env: IpcEnvelope = match serde_json::from_str(&line) {
        Ok(e) => e,
        Err(e) => {
            let _ = write_ipc_resp(&mut write_half, err_resp(format!("bad request: {e}"))).await;
            return;
        }
    };

    let provided_hash = blake3::hash(env.token.as_bytes());
    let auth_ok: bool = provided_hash.as_bytes().ct_eq(&expected_token_hash).into();
    if !auth_ok {
        let _ = write_ipc_resp(&mut write_half, err_resp("unauthorized IPC token")).await;
        return;
    }

    let resp = dispatch_ipc(engine, env.req).await;
    let _ = write_ipc_resp(&mut write_half, resp).await;
}

async fn write_ipc_resp(
    w: &mut tokio::net::tcp::OwnedWriteHalf,
    resp: IpcResponse,
) -> io::Result<()> {
    let mut json = serde_json::to_string(&resp).unwrap_or_default();
    json.push('\n');
    w.write_all(json.as_bytes()).await
}

fn is_hydratable_text_rep(rep_type: PasteType) -> bool {
    matches!(
        rep_type,
        PasteType::Text | PasteType::Url | PasteType::Color | PasteType::Html | PasteType::Rtf
    )
}

async fn hydrate_text_representations(engine: &Arc<UniSyncEngine>, rec: &mut PasteRecord) {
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
            warn!(
                item_id = %item_id,
                rep_type = ?rep.rep_type,
                bytes = bref.total_size_bytes,
                "skipping spilled text representation exceeding inline hydration cap"
            );
            continue;
        }
        match engine.load_representation_bytes(item_id, rep, origin).await {
            Ok(bytes) => {
                rep.inline_data = Some(bytes);
            }
            Err(err) => {
                warn!(
                    item_id = %item_id,
                    rep_type = ?rep.rep_type,
                    "failed hydrating spilled representation: {err}"
                );
            }
        }
    }
}

fn cli_member(member: &DeviceProfile) -> MemberView {
    MemberView {
        device_id: member.device_id.to_hex(),
        device_name: member.device_name.clone(),
        platform: member.platform.display_name().to_string(),
        iroh_node_id: member.iroh_node_id.clone(),
        endpoints: member
            .endpoints
            .iter()
            .filter_map(|endpoint| format_socket(&endpoint.ip, endpoint.port))
            .collect(),
    }
}

async fn status_payload(engine: &Arc<UniSyncEngine>) -> serde_json::Value {
    let snap = engine.circle_snapshot();
    let prof = engine.local_profile();
    let connected = engine
        .connected_peers()
        .await
        .into_iter()
        .map(|(id, tier)| (id.to_hex(), format!("{tier:?}")))
        .collect::<Vec<_>>();
    let discovered = engine
        .discovered_peers()
        .iter()
        .map(|peer| {
            let endpoints: Vec<String> = peer
                .endpoints
                .iter()
                .filter_map(|endpoint| format_socket(&endpoint.ip, endpoint.port))
                .collect();
            DiscoveredView {
                device_id: peer.device_id.to_hex(),
                device_name: peer.device_name.clone(),
                platform: peer.platform.display_name().to_string(),
                addr: endpoints.first().cloned(),
                iroh_node_id: peer.iroh_node_id.clone(),
                has_direct_endpoint: !endpoints.is_empty(),
                supports_nearby_pairing: peer.supports_nearby_pairing,
            }
        })
        .collect::<Vec<_>>();
    let members = engine.active_members();
    let mut diagnostics = HashMap::new();
    for member in &members {
        let diag = engine.peer_diagnostics(member.device_id);
        diagnostics.insert(
            member.device_id.to_hex(),
            DiagnosticsView {
                last_seen_ms: diag.last_seen_ms,
                last_connected_ms: diag.last_connected_ms,
                last_error: diag.last_error,
                next_retry_ms: diag.next_retry_ms,
            },
        );
    }
    let presence = assemble_presence(
        &engine.device_id().to_hex(),
        &members.iter().map(cli_member).collect::<Vec<_>>(),
        &connected,
        &discovered,
        &diagnostics,
    );
    let connected_peers: Vec<serde_json::Value> = presence
        .peers
        .iter()
        .filter(|peer| peer.connected && !peer.is_self)
        .map(|peer| {
            serde_json::json!({
                "device_id": peer.device_id,
                "tier": peer.transport_tier,
            })
        })
        .collect();
    serde_json::json!({
        "device_id": engine.device_id().to_hex(),
        "device_name": prof.device_name,
        "platform": prof.platform.display_name(),
        "quic_addr": engine.local_quic_addr().to_string(),
        "endpoints": prof.endpoints.iter().map(|endpoint| format!("{}:{} ({:?})", endpoint.ip, endpoint.port, endpoint.tier)).collect::<Vec<_>>(),
        "iroh_node_id": engine.iroh_node_id(),
        "circle_id": snap.as_ref().map(|circle| circle.latest_epoch.body.circle_id.to_hex()),
        "circle_epoch": snap.as_ref().map(|circle| circle.latest_epoch.body.epoch).unwrap_or(0),
        "members": presence.peers.clone(),
        "peers": presence.peers,
        "nearby_unpaired": presence.nearby_unpaired,
        "connected_peers": connected_peers,
    })
}

fn ipc_item_json(r: &PasteRecord) -> serde_json::Value {
    serde_json::json!({
        "id": r.id.to_string(),
        "type": format!("{:?}", r.primary_type),
        "preview": r.plain_text_preview().unwrap_or_default(),
        "pinned": r.is_pinned,
        "tags": r.tags,
        "size_bytes": r.total_size_bytes,
        "origin_device_id": r.origin_device_id.to_hex(),
        "updated_ms": r.updated_hlc.physical_ms,
        "expires_at_ms": r.expires_at_ms,
        "otp_info": r.otp_info,
        "smart_lens": classify_smart_lens(r),
        "detected_entities": detect_entities(r),
    })
}

async fn dispatch_ipc(engine: Arc<UniSyncEngine>, req: IpcRequest) -> IpcResponse {
    match req {
        IpcRequest::Status => ok_json(status_payload(&engine).await),
        IpcRequest::History {
            query,
            smart_lens,
            pinned_only,
            limit,
        } => {
            let parsed_lens = match smart_lens.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(raw) => match SmartLens::from_str_loose(raw) {
                    Some(l) => Some(l),
                    None => return err_resp(format!("unknown smart_lens: {raw}")),
                },
                None => None,
            };
            match engine.search(&SearchFilter {
                query,
                smart_lens: parsed_lens,
                pinned_only,
                limit,
                ..Default::default()
            }) {
                Ok(items) => {
                    let list: Vec<serde_json::Value> = items.iter().map(ipc_item_json).collect();
                    ok_json(serde_json::Value::Array(list))
                }
                Err(e) => err_resp(e.to_string()),
            }
        }
        IpcRequest::CopyText { text } => {
            match engine
                .capture_local_text(
                    text,
                    None,
                    None,
                    &ClipboardProbe {
                        source_app_name: Some("unisync-cli".into()),
                        ..Default::default()
                    },
                )
                .await
            {
                Ok(Some(rec)) => ok_json(serde_json::json!({
                    "id": rec.id.to_string(),
                    "type": format!("{:?}", rec.primary_type),
                    "size_bytes": rec.total_size_bytes,
                })),
                Ok(None) => err_resp("item suppressed by dedup or policy"),
                Err(e) => err_resp(e.to_string()),
            }
        }
        IpcRequest::AddClipboardText {
            text,
            tags,
            sync_to_circle,
        } => {
            let size = text.len() as u64;
            if size > unisync_protocol::DEFAULT_MAX_INLINE_BYTES as u64 {
                return err_resp("clipboard text payload exceeds limit");
            }
            if sync_to_circle {
                match engine
                    .capture_local_text(
                        text,
                        None,
                        None,
                        &ClipboardProbe {
                            source_app_id: Some("org.unisync.mcp".into()),
                            source_app_name: Some("unisync-mcp".into()),
                            ..Default::default()
                        },
                    )
                    .await
                {
                    Ok(Some(rec)) => {
                        if !tags.is_empty() {
                            let _ = engine.set_tags(rec.id, tags).await;
                        }
                        ok_json(serde_json::json!({
                            "id": rec.id.to_string(),
                            "synced_to_circle": true,
                            "size_bytes": size,
                        }))
                    }
                    Ok(None) => err_resp("clipboard item was suppressed by policy"),
                    Err(e) => err_resp(e.to_string()),
                }
            } else {
                let bytes = text.into_bytes();
                let hash = *blake3::hash(&bytes).as_bytes();
                let clock = match engine.storage().restored_clock(engine.device_id()) {
                    Ok(c) => c,
                    Err(e) => return err_resp(e.to_string()),
                };
                let hlc = clock.tick();
                let rec = unisync_protocol::PasteRecord {
                    id: Uuid::now_v7(),
                    origin_device_id: engine.device_id(),
                    created_hlc: hlc,
                    updated_hlc: hlc,
                    primary_type: PasteType::Text,
                    content_hash: hash,
                    representations: vec![unisync_protocol::PasteRepresentation {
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
                    relay_seen: vec![engine.device_id()],
                    otp_info: None,
                };
                match engine.storage().insert_scoped_paste(
                    &rec,
                    &[],
                    true,
                    unisync_protocol::SharingScope::Local,
                ) {
                    Ok(
                        unisync_core::InsertOutcome::Inserted(saved)
                        | unisync_core::InsertOutcome::PromotedExisting(saved),
                    ) => ok_json(serde_json::json!({
                        "id": saved.id.to_string(),
                        "synced_to_circle": false,
                        "size_bytes": size,
                    })),
                    Ok(_) => err_resp("clipboard item was not saved"),
                    Err(e) => err_resp(e.to_string()),
                }
            }
        }
        IpcRequest::CopyFiles { paths } => {
            match engine
                .capture_local_files(
                    paths,
                    &ClipboardProbe {
                        source_app_name: Some("unisync-cli".into()),
                        ..Default::default()
                    },
                )
                .await
            {
                Ok(Some(rec)) => ok_json(serde_json::json!({
                    "id": rec.id.to_string(),
                    "type": "File",
                    "size_bytes": rec.total_size_bytes,
                })),
                Ok(None) => err_resp("no readable files provided"),
                Err(e) => err_resp(e.to_string()),
            }
        }
        IpcRequest::GetPaste { id } => {
            let rec_opt = if let Some(id_str) = id {
                match Uuid::parse_str(&id_str) {
                    Ok(u) => engine
                        .storage()
                        .get_item(u)
                        .ok()
                        .flatten()
                        .filter(|r| !r.is_deleted),
                    Err(e) => return err_resp(e.to_string()),
                }
            } else {
                engine
                    .search(&SearchFilter {
                        limit: 1,
                        ..Default::default()
                    })
                    .ok()
                    .and_then(|mut v| v.pop())
            };
            match rec_opt {
                Some(mut r) => {
                    hydrate_text_representations(&engine, &mut r).await;
                    let text = [PasteType::Text, PasteType::Url, PasteType::Color]
                        .into_iter()
                        .find_map(|kind| {
                            r.representations
                                .iter()
                                .find(|rep| rep.rep_type == kind)
                                .and_then(|rep| rep.inline_data.as_deref())
                                .and_then(|b| std::str::from_utf8(b).ok())
                                .map(str::to_owned)
                        });
                    let html = r
                        .representations
                        .iter()
                        .find(|rep| rep.rep_type == PasteType::Html)
                        .and_then(|rep| rep.inline_data.as_deref())
                        .and_then(|b| std::str::from_utf8(b).ok())
                        .map(str::to_owned);
                    let rtf = r
                        .representations
                        .iter()
                        .find(|rep| rep.rep_type == PasteType::Rtf)
                        .and_then(|rep| rep.inline_data.as_deref())
                        .map(|b| String::from_utf8_lossy(b).into_owned());
                    let preview = r.plain_text_preview().unwrap_or_default();
                    ok_json(serde_json::json!({
                        "id": r.id.to_string(),
                        "type": format!("{:?}", r.primary_type),
                        "preview": preview,
                        "text": text,
                        "html": html,
                        "rtf": rtf,
                        "pinned": r.is_pinned,
                        "tags": r.tags,
                        "size_bytes": r.total_size_bytes,
                        "is_file": r.primary_type == PasteType::File,
                    }))
                }
                None => err_resp("no clipboard item found"),
            }
        }
        IpcRequest::PullBlob { item_id, out_path } => {
            let Ok(id) = Uuid::parse_str(&item_id) else {
                return err_resp("invalid UUID");
            };
            let rec = match engine.storage().get_item(id) {
                Ok(Some(rec)) if !rec.is_deleted => rec,
                Ok(_) => return err_resp("item not found"),
                Err(e) => return err_resp(e.to_string()),
            };
            let Some(bref) = rec.representations.iter().find_map(|r| r.blob_ref.as_ref()) else {
                return err_resp("item has no binary blob");
            };
            if bref.file_manifest.len() > 1
                || bref.file_manifest.first().is_some_and(|e| e.is_dir)
            {
                return match engine.stage_file_bundle(&rec, &out_path).await {
                    Ok(paths) => ok_json(serde_json::json!({
                        "saved_to": out_path.to_string_lossy(),
                        "paths": paths.iter().map(|p| p.to_string_lossy().to_string()).collect::<Vec<_>>(),
                        "bytes": bref.total_size_bytes,
                        "blake3": hex::encode(bref.blob_hash),
                    })),
                    Err(e) => err_resp(e.to_string()),
                };
            }
            match engine
                .pull_remote_blob_to_path(
                    id,
                    bref.blob_hash,
                    bref.total_size_bytes,
                    Some(rec.origin_device_id),
                    &out_path,
                )
                .await
            {
                Ok(saved) => ok_json(serde_json::json!({
                    "saved_to": saved.to_string_lossy(),
                    "bytes": bref.total_size_bytes,
                    "blake3": hex::encode(bref.blob_hash),
                })),
                Err(e) => err_resp(e.to_string()),
            }
        }
        IpcRequest::Delete {
            item_id,
            local_only,
        } => match Uuid::parse_str(&item_id) {
            Ok(id) => match engine.delete_item(id, local_only).await {
                Ok(changed) => ok_json(serde_json::json!({ "deleted": changed })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::Restore { item_id } => match Uuid::parse_str(&item_id) {
            Ok(id) => match engine.restore_item(id).await {
                Ok(restored) => ok_json(serde_json::json!({ "restored": restored })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::Pin { item_id, pinned } => match Uuid::parse_str(&item_id) {
            Ok(id) => match engine.set_pinned(id, pinned).await {
                Ok(changed) => ok_json(serde_json::json!({ "pinned": pinned, "changed": changed })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::Tag { item_id, tags } => match Uuid::parse_str(&item_id) {
            Ok(id) => match engine.set_tags(id, tags.clone()).await {
                Ok(changed) => ok_json(serde_json::json!({ "tags": tags, "changed": changed })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::ActiveOtps => match engine.list_active_otps() {
            Ok(items) => {
                let list: Vec<serde_json::Value> = items.iter().map(ipc_item_json).collect();
                ok_json(serde_json::Value::Array(list))
            }
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::CaptureOtp { input } => match engine.capture_otp(input).await {
            Ok(Some(rec)) => ok_json(ipc_item_json(&rec)),
            Ok(None) => ok_json(serde_json::Value::Null),
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::ConsumeOtp { item_id, burn } => match Uuid::parse_str(item_id.trim()) {
            Ok(id) => match engine.consume_otp(id, burn).await {
                Ok(changed) => ok_json(serde_json::json!({ "consumed": changed, "burned": burn })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::DismissOtp {
            item_id,
            suppress_sender,
        } => match Uuid::parse_str(item_id.trim()) {
            Ok(id) => match engine.dismiss_otp(id, suppress_sender).await {
                Ok(changed) => ok_json(serde_json::json!({
                    "dismissed": changed,
                    "suppressed": suppress_sender
                })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::GetOtpConfig => ok_json(serde_json::to_value(engine.otp_config()).unwrap_or_default()),
        IpcRequest::SetOtpConfig { config } => match engine.set_otp_config(config) {
            Ok(saved) => ok_json(serde_json::to_value(saved).unwrap_or_default()),
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::SmartLensCounts => match engine.smart_lens_counts() {
            Ok(counts) => ok_json(serde_json::to_value(counts).unwrap_or_default()),
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::PairShowPin { ttl } => {
            match engine.start_pairing_acceptor(PairingMode::Pin6, ttl) {
                Ok(o) => ok_json(serde_json::json!({
                    "pin6": o.pin6,
                    "expires_at_ms": o.expires_at_ms,
                    "quic_addr": engine.local_quic_addr().to_string(),
                    "iroh_node_id": engine.iroh_node_id(),
                    "endpoints": engine.local_profile().endpoints.iter().map(|e| format!("{}:{}", e.ip, e.port)).collect::<Vec<_>>(),
                })),
                Err(e) => err_resp(e.to_string()),
            }
        }
        IpcRequest::PairShowQr { ttl } => {
            match engine.start_pairing_acceptor(PairingMode::QrSecret, ttl) {
                Ok(o) => ok_json(serde_json::json!({
                    "qr_uri": o.qr_uri,
                    "expires_at_ms": o.expires_at_ms,
                    "iroh_node_id": engine.iroh_node_id(),
                })),
                Err(e) => err_resp(e.to_string()),
            }
        }
        IpcRequest::PairWithPin { addr, pin } => {
            let res = if let Ok(sock) = addr.parse::<SocketAddr>() {
                engine.pair_with_pin(sock, &pin).await
            } else {
                engine.pair_with_iroh_pin(&addr, &pin).await
            };
            match res {
                Ok(peer) => ok_json(serde_json::json!({
                    "paired_with": peer.device_name,
                    "peer_device_id": peer.device_id.to_hex(),
                    "circle_members": engine.active_members().len(),
                })),
                Err(e) => err_resp(e.to_string()),
            }
        }
        IpcRequest::PairWithQr { uri } => match engine.pair_with_qr_uri(&uri).await {
            Ok(peer) => ok_json(serde_json::json!({
                "paired_with": peer.device_name,
                "peer_device_id": peer.device_id.to_hex(),
                "circle_members": engine.active_members().len(),
            })),
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::Revoke { device_id, reason } => match DeviceId::from_hex(&device_id) {
            Ok(id) => match engine.revoke_device(id, reason).await {
                Ok(()) => ok_json(serde_json::json!({ "revoked": device_id })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::ExportBackup { path, passphrase } => match engine.export_backup(&passphrase) {
            Ok(bytes) => match std::fs::write(&path, &bytes) {
                Ok(()) => ok_json(serde_json::json!({ "path": path, "bytes": bytes.len() })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::ImportBackup { path, passphrase } => match std::fs::read(&path) {
            Ok(bytes) => match engine.import_backup(&bytes, &passphrase) {
                Ok(count) => ok_json(serde_json::json!({ "imported": count })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::SendFiles { peer, paths, note } => {
            let target_id = DeviceId::from_hex(peer.trim()).ok().or_else(|| {
                let want = peer.trim().to_ascii_lowercase();
                engine
                    .active_members()
                    .into_iter()
                    .find(|m| {
                        m.device_id != engine.device_id()
                            && (m.device_name.to_ascii_lowercase() == want
                                || m.device_name.to_ascii_lowercase().contains(&want)
                                || m.device_id.to_hex().starts_with(&want))
                    })
                    .map(|m| m.device_id)
            });
            let Some(peer_id) = target_id else {
                return err_resp(format!("no circle peer matching '{peer}'"));
            };
            if let Err(error) = engine.ensure_connected(peer_id).await {
                return err_resp(error.to_string());
            }
            match engine.send_files_to_peer(peer_id, paths, note).await {
                Ok(snap) => ok_json(serde_json::to_value(&snap).unwrap_or_default()),
                Err(e) => err_resp(e.to_string()),
            }
        }
        IpcRequest::ListTransfers => {
            let list = engine.list_transfers();
            ok_json(serde_json::to_value(&list).unwrap_or_default())
        }
        IpcRequest::AcceptTransfer { transfer_id, dir } => match Uuid::parse_str(&transfer_id) {
            Ok(id) => match engine.accept_transfer(id, dir).await {
                Ok(snap) => ok_json(serde_json::to_value(&snap).unwrap_or_default()),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::DeclineTransfer {
            transfer_id,
            reason,
        } => match Uuid::parse_str(&transfer_id) {
            Ok(id) => match engine.decline_transfer(id, reason).await {
                Ok(()) => ok_json(serde_json::json!({ "declined": transfer_id })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::CancelTransfer {
            transfer_id,
            reason,
        } => match Uuid::parse_str(&transfer_id) {
            Ok(id) => match engine.cancel_transfer(id, reason).await {
                Ok(()) => ok_json(serde_json::json!({ "cancelled": transfer_id })),
                Err(e) => err_resp(e.to_string()),
            },
            Err(e) => err_resp(e.to_string()),
        },
    }
}

fn ok_json(data: serde_json::Value) -> IpcResponse {
    IpcResponse {
        ok: true,
        data,
        error: None,
    }
}

fn err_resp(msg: impl Into<String>) -> IpcResponse {
    IpcResponse {
        ok: false,
        data: serde_json::Value::Null,
        error: Some(msg.into()),
    }
}

/// Listener published by whichever process owns the data directory.
pub struct OwnerIpc {
    pub addr: SocketAddr,
    endpoint_path: PathBuf,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for OwnerIpc {
    fn drop(&mut self) {
        if let Some(task) = self
            .task
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            task.abort();
        }
        let _ = std::fs::remove_file(&self.endpoint_path);
    }
}

/// Binds `127.0.0.1:0`, writes `cli-endpoint.json`, and serves the existing CLI commands
/// on `engine`. The caller must already own `data_dir` so a second engine cannot start.
pub async fn serve_owner_ipc(engine: Arc<UniSyncEngine>, data_dir: &Path) -> io::Result<OwnerIpc> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let mut token_bytes = [0u8; 32];
    OsRng.fill_bytes(&mut token_bytes);
    let bearer_token = hex::encode(token_bytes);
    let endpoint_path = endpoint_file_path(data_dir);
    write_endpoint_file(
        &endpoint_path,
        &CliEndpointFile {
            pid: std::process::id(),
            addr: addr.to_string(),
            bearer_token: bearer_token.clone(),
            api_version: 1,
        },
    )?;
    let expected_hash = *blake3::hash(bearer_token.as_bytes()).as_bytes();
    let conn_limit = Arc::new(Semaphore::new(MAX_IPC_CONNECTIONS));
    let task = tokio::spawn(async move {
        loop {
            let Ok(permit) = conn_limit.clone().acquire_owned().await else {
                break;
            };
            let stream = match listener.accept().await {
                Ok((stream, _)) => stream,
                Err(err) => {
                    warn!("owner IPC accept error: {err}");
                    drop(permit);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            };
            let engine = engine.clone();
            tokio::spawn(async move {
                let _permit = permit;
                handle_ipc_client(stream, engine, expected_hash).await;
            });
        }
    });
    Ok(OwnerIpc {
        addr,
        endpoint_path,
        task: Mutex::new(Some(task)),
    })
}

#[cfg(windows)]
fn restrict_file_to_current_user(path: &Path) -> io::Result<()> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_USER_CLASS: u32 = 1;
    const SDDL_REVISION_1: u32 = 1;
    const DACL_SECURITY_INFORMATION: u32 = 0x0000_0004;
    const PROTECTED_DACL_SECURITY_INFORMATION: u32 = 0x8000_0000;
    const SE_FILE_OBJECT: u32 = 1;

    #[repr(C)]
    struct SidAndAttributes {
        sid: *mut c_void,
        attributes: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn CloseHandle(h: *mut c_void) -> i32;
        fn LocalFree(ptr: *mut c_void) -> *mut c_void;
    }
    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(proc: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
        fn GetTokenInformation(
            token: *mut c_void,
            info_class: u32,
            info: *mut c_void,
            info_len: u32,
            ret_len: *mut u32,
        ) -> i32;
        fn ConvertSidToStringSidW(sid: *mut c_void, out_str: *mut *mut u16) -> i32;
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl: *const u16,
            rev: u32,
            sd_out: *mut *mut c_void,
            sd_size: *mut u32,
        ) -> i32;
        fn GetSecurityDescriptorDacl(
            sd: *mut c_void,
            present: *mut i32,
            dacl: *mut *mut c_void,
            defaulted: *mut i32,
        ) -> i32;
        fn SetNamedSecurityInfoW(
            object_name: *const u16,
            object_type: u32,
            sec_info: u32,
            owner: *mut c_void,
            group: *mut c_void,
            dacl: *mut c_void,
            sacl: *mut c_void,
        ) -> u32;
    }

    // SAFETY: Standard Win32 ACL restriction scoping `path` to current user SID + SYSTEM.
    unsafe {
        let mut token: *mut c_void = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut needed: u32 = 0;
        let _ = GetTokenInformation(token, TOKEN_USER_CLASS, ptr::null_mut(), 0, &mut needed);
        if needed == 0 {
            CloseHandle(token);
            return Err(io::Error::last_os_error());
        }
        let mut buf = vec![0u8; needed as usize];
        let ok = GetTokenInformation(
            token,
            TOKEN_USER_CLASS,
            buf.as_mut_ptr().cast::<c_void>(),
            needed,
            &mut needed,
        );
        CloseHandle(token);
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let sid = (*(buf.as_ptr().cast::<SidAndAttributes>())).sid;
        let mut sid_wide_ptr: *mut u16 = ptr::null_mut();
        if ConvertSidToStringSidW(sid, &mut sid_wide_ptr) == 0 || sid_wide_ptr.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut len = 0usize;
        while *sid_wide_ptr.add(len) != 0 {
            len += 1;
        }
        let sid_str = String::from_utf16_lossy(std::slice::from_raw_parts(sid_wide_ptr, len));
        LocalFree(sid_wide_ptr.cast::<c_void>());

        let sddl = format!("D:P(A;;FA;;;{sid_str})(A;;FA;;;SY)");
        let sddl_wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
        let mut sd: *mut c_void = ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl_wide.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            ptr::null_mut(),
        ) == 0
            || sd.is_null()
        {
            return Err(io::Error::last_os_error());
        }
        let mut present = 0i32;
        let mut dacl: *mut c_void = ptr::null_mut();
        let mut defaulted = 0i32;
        let got_dacl = GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted);
        let status = if got_dacl != 0 && present != 0 {
            let path_wide: Vec<u16> = path
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            SetNamedSecurityInfoW(
                path_wide.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                dacl,
                ptr::null_mut(),
            )
        } else {
            1
        };
        LocalFree(sd);
        if status == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(status as i32))
        }
    }
}

#[cfg(windows)]
fn replace_file_atomic(src: &Path, dst: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;

    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(src: *const u16, dst: *const u16, flags: u32) -> i32;
    }

    let src_wide: Vec<u16> = src
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst_wide: Vec<u16> = dst
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    // SAFETY: Both pointers are valid NUL-terminated UTF-16 paths.
    let ok = unsafe {
        MoveFileExW(
            src_wide.as_ptr(),
            dst_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(windows))]
fn replace_file_atomic(src: &Path, dst: &Path) -> io::Result<()> {
    std::fs::rename(src, dst)
}

fn write_endpoint_file(path: &Path, file: &CliEndpointFile) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;

    let mut nonce = [0u8; 8];
    OsRng.fill_bytes(&mut nonce);
    let tmp = parent.join(format!(
        ".cli-endpoint.{}.{}.tmp",
        std::process::id(),
        hex::encode(nonce)
    ));

    let payload = format!(
        "{}\n",
        serde_json::to_string_pretty(file).map_err(io::Error::other)?
    );

    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let write_res = (|| -> io::Result<()> {
        let mut out = opts.open(&tmp)?;
        #[cfg(windows)]
        {
            // Restrict DACL before writing bearer token bytes.
            if let Err(err) = restrict_file_to_current_user(&tmp) {
                warn!("could not tighten Windows ACL on cli-endpoint temp file: {err}");
            }
        }
        out.write_all(payload.as_bytes())?;
        out.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }

    if let Err(err) = replace_file_atomic(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

/// Reads `cli-endpoint.json` or prints why the CLI cannot reach the running owner.
pub fn load_owner_endpoint(data_dir: &Path) -> Result<(), i32> {
    let ep_path = endpoint_file_path(data_dir);
    if ep_path.is_file() {
        return Ok(());
    }
    if let Some(owner) = unisync_presence::read_live_owner(data_dir) {
        eprintln!(
            "UniSync data directory is owned by the {} process (pid {}), but it has not published {}.",
            owner.role,
            owner.pid,
            ep_path.display()
        );
    } else {
        eprintln!(
            "UniSync is not running (missing {}). Start the desktop app or `unisync daemon`.",
            ep_path.display()
        );
    }
    Err(3)
}

/// Same client path `unisync status` uses: read the owner endpoint and send one command.
pub async fn transact(data_dir: &Path, req: IpcRequest) -> Result<IpcResponse, i32> {
    load_owner_endpoint(data_dir)?;
    let ep_path = endpoint_file_path(data_dir);
    let raw = std::fs::read_to_string(&ep_path).map_err(|error| {
        eprintln!("could not read {}: {error}", ep_path.display());
        3
    })?;
    let ep: CliEndpointFile = serde_json::from_str(&raw).map_err(|error| {
        eprintln!("corrupt cli-endpoint.json: {error}");
        1
    })?;
    let mut stream = TcpStream::connect(&ep.addr).await.map_err(|error| {
        eprintln!(
            "Failed to connect to the UniSync owner at {}: {error}",
            ep.addr
        );
        3
    })?;
    let mut line = serde_json::to_string(&IpcEnvelope {
        token: ep.bearer_token,
        req,
    })
    .unwrap_or_default();
    line.push('\n');
    stream.write_all(line.as_bytes()).await.map_err(|_| 1)?;
    let mut reader = BufReader::new(stream);
    let mut resp_line = String::new();
    reader.read_line(&mut resp_line).await.map_err(|_| 1)?;
    serde_json::from_str(&resp_line).map_err(|error| {
        eprintln!("Invalid IPC response: {error}");
        1
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};
    use unisync_core::EngineConfig;
    use unisync_protocol::PlatformKind;

    #[tokio::test]
    async fn desktop_owner_serves_cli_commands_and_enforces_ipc_hardening() {
        let dir = std::env::temp_dir().join(format!(
            "unisync-owner-ipc-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let owner = unisync_presence::try_acquire_data_dir(&dir, "desktop").unwrap();
        let mut cfg = EngineConfig::default_for(dir.clone(), "Desk".into(), PlatformKind::MacOs);
        cfg.bind_addr = std::net::SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        let engine = UniSyncEngine::start(cfg).await.expect("engine");
        let ipc = serve_owner_ipc(engine.clone(), &dir).await.expect("ipc");

        let busy = unisync_presence::try_acquire_data_dir(&dir, "daemon").unwrap_err();
        assert!(busy.to_string().contains("desktop"));

        let status = transact(&dir, IpcRequest::Status).await.expect("status");
        assert!(status.ok, "{status:?}");
        assert_eq!(
            status.data["device_id"].as_str(),
            Some(engine.device_id().to_hex().as_str())
        );

        // Copy + delete -> GetPaste must NOT return deleted item
        let copied = transact(
            &dir,
            IpcRequest::CopyText {
                text: "ephemeral-secret".into(),
            },
        )
        .await
        .expect("copy");
        assert!(copied.ok);
        let item_id = copied.data["id"].as_str().unwrap().to_string();
        let del = transact(
            &dir,
            IpcRequest::Delete {
                item_id: item_id.clone(),
                local_only: false,
            },
        )
        .await
        .expect("delete");
        assert!(del.ok);
        let ghost = transact(
            &dir,
            IpcRequest::GetPaste {
                id: Some(item_id),
            },
        )
        .await
        .expect("get deleted");
        assert!(!ghost.ok);

        // Forged token rejected
        let endpoint = std::fs::read_to_string(endpoint_file_path(&dir)).unwrap();
        let mut forged: CliEndpointFile = serde_json::from_str(&endpoint).unwrap();
        forged.bearer_token = "0".repeat(64);
        let mut stream = TcpStream::connect(&forged.addr).await.unwrap();
        let mut line = serde_json::to_string(&IpcEnvelope {
            token: forged.bearer_token,
            req: IpcRequest::Status,
        })
        .unwrap();
        line.push('\n');
        stream.write_all(line.as_bytes()).await.unwrap();
        let mut reader = BufReader::new(stream);
        let mut response = String::new();
        reader.read_line(&mut response).await.unwrap();
        let denied: IpcResponse = serde_json::from_str(&response).unwrap();
        assert!(!denied.ok);
        assert_eq!(denied.error.as_deref(), Some("unauthorized IPC token"));

        // Oversized unauthenticated IPC frame rejected without OOM
        let mut flood = TcpStream::connect(&forged.addr).await.unwrap();
        let chunk = vec![b'A'; 1024 * 1024];
        for _ in 0..9 {
            if flood.write_all(&chunk).await.is_err() {
                break;
            }
        }
        let mut resp_reader = BufReader::new(flood);
        let mut flood_resp = String::new();
        let _ = resp_reader.read_line(&mut flood_resp).await;
        if !flood_resp.is_empty() {
            let parsed: IpcResponse = serde_json::from_str(&flood_resp).unwrap();
            assert!(!parsed.ok);
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(endpoint_file_path(&dir))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        drop(ipc);
        assert!(!endpoint_file_path(&dir).exists());
        engine.shutdown();
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn get_paste_hydrates_spilled_text_html_and_rtf() {
        let dir = std::env::temp_dir().join(format!(
            "unisync-owner-ipc-spilled-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let owner = unisync_presence::try_acquire_data_dir(&dir, "desktop").unwrap();
        let mut cfg = EngineConfig::default_for(dir.clone(), "Desk".into(), PlatformKind::Windows);
        cfg.bind_addr = std::net::SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        cfg.enable_mdns = false;
        cfg.enable_iroh = false;
        let engine = UniSyncEngine::start(cfg).await.expect("engine");
        let ipc = serve_owner_ipc(engine.clone(), &dir).await.expect("ipc");

        // Create >64 KiB plain text, HTML, and RTF so every representation spills to BlobStore.
        let large_text = format!("TEXT-START-{}-TEXT-END", "x".repeat(85 * 1024));
        let large_html = format!("<p>HTML-START-{}-HTML-END</p>", "h".repeat(70 * 1024));
        let large_rtf = format!(r"{{\rtf1 RTF-START-{}-RTF-END}}", "r".repeat(70 * 1024));
        let saved = engine
            .capture_local_text(
                large_text.clone(),
                Some(large_html.clone()),
                Some(large_rtf.clone().into_bytes()),
                &ClipboardProbe::default(),
            )
            .await
            .expect("capture spilled text")
            .expect("record saved");

        // Confirm raw SQLCipher record carries spilled BlobRefs and truncated 8 KiB preview.
        let stored = engine.storage().get_item(saved.id).unwrap().unwrap();
        assert!(
            stored.plain_text_preview().unwrap().len() <= 8 * 1024,
            "expected raw stored preview to be truncated to <= 8 KiB"
        );
        assert!(stored
            .representations
            .iter()
            .filter(|rep| is_hydratable_text_rep(rep.rep_type))
            .all(|rep| rep.blob_ref.is_some()));

        // IpcRequest::GetPaste must hydrate the full bytes of text, HTML, and RTF.
        let resp = transact(
            &dir,
            IpcRequest::GetPaste {
                id: Some(saved.id.to_string()),
            },
        )
        .await
        .expect("get spilled paste");
        assert!(resp.ok, "{resp:?}");
        assert_eq!(resp.data["preview"].as_str(), Some(large_text.as_str()));
        assert_eq!(resp.data["text"].as_str(), Some(large_text.as_str()));
        assert_eq!(resp.data["html"].as_str(), Some(large_html.as_str()));
        assert_eq!(resp.data["rtf"].as_str(), Some(large_rtf.as_str()));

        drop(ipc);
        engine.shutdown();
        drop(owner);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
