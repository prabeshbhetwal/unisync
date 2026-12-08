//! Authenticated local IPC shared by the headless daemon and the desktop owner.
//!
//! One process holds the data-directory lock and the engine. It publishes
//! `<data_dir>/cli-endpoint.json` (`0600` on Unix) and serves the same request
//! set the CLI has always sent. A second engine is not started.

use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use unisync_core::{ClipboardProbe, SearchFilter, UniSyncEngine};
use unisync_presence::{
    assemble_presence, format_socket, DiagnosticsView, DiscoveredView, MemberView,
};
use unisync_protocol::{DeviceId, DeviceProfile, PairingMode, PasteType};
use uuid::Uuid;

/// Persisted inside `<data_dir>/cli-endpoint.json` (`0600` on Unix) so only the owning OS user
/// can authenticate against the running daemon.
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
        pinned_only: bool,
        limit: u32,
    },
    CopyText {
        text: String,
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
    Pin {
        item_id: String,
        pinned: bool,
    },
    Tag {
        item_id: String,
        tags: Vec<String>,
    },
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

async fn handle_ipc_client(stream: TcpStream, engine: Arc<UniSyncEngine>, expected_token: &str) {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();
    if reader.read_line(&mut line).await.is_err() || line.trim().is_empty() {
        return;
    }

    let env: IpcEnvelope = match serde_json::from_str(&line) {
        Ok(e) => e,
        Err(e) => {
            let _ = write_ipc_resp(
                &mut write_half,
                IpcResponse {
                    ok: false,
                    data: serde_json::Value::Null,
                    error: Some(format!("bad request: {e}")),
                },
            )
            .await;
            return;
        }
    };

    if env.token != expected_token {
        let _ = write_ipc_resp(
            &mut write_half,
            IpcResponse {
                ok: false,
                data: serde_json::Value::Null,
                error: Some("unauthorized IPC token".into()),
            },
        )
        .await;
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

async fn dispatch_ipc(engine: Arc<UniSyncEngine>, req: IpcRequest) -> IpcResponse {
    match req {
        IpcRequest::Status => ok_json(status_payload(&engine).await),
        IpcRequest::History {
            query,
            pinned_only,
            limit,
        } => match engine.search(&SearchFilter {
            query,
            pinned_only,
            limit,
            ..Default::default()
        }) {
            Ok(items) => {
                let list: Vec<serde_json::Value> = items
                    .into_iter()
                    .map(|r| {
                        serde_json::json!({
                            "id": r.id.to_string(),
                            "type": format!("{:?}", r.primary_type),
                            "preview": r.plain_text_preview().unwrap_or_default(),
                            "pinned": r.is_pinned,
                            "tags": r.tags,
                            "size_bytes": r.total_size_bytes,
                            "origin_device_id": r.origin_device_id.to_hex(),
                            "updated_ms": r.updated_hlc.physical_ms,
                        })
                    })
                    .collect();
                ok_json(serde_json::Value::Array(list))
            }
            Err(e) => err_resp(e.to_string()),
        },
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
                    Ok(u) => engine.storage().get_item(u).ok().flatten(),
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
                Some(r) => ok_json(serde_json::json!({
                    "id": r.id.to_string(),
                    "type": format!("{:?}", r.primary_type),
                    "preview": r.plain_text_preview().unwrap_or_default(),
                    "pinned": r.is_pinned,
                    "tags": r.tags,
                    "size_bytes": r.total_size_bytes,
                    "is_file": r.primary_type == PasteType::File,
                })),
                None => err_resp("no clipboard item found"),
            }
        }
        IpcRequest::PullBlob { item_id, out_path } => {
            let Ok(id) = Uuid::parse_str(&item_id) else {
                return err_resp("invalid UUID");
            };
            let Ok(Some(rec)) = engine.storage().get_item(id) else {
                return err_resp("item not found");
            };
            let Some(bref) = rec.representations.iter().find_map(|r| r.blob_ref.as_ref()) else {
                return err_resp("item has no binary blob");
            };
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
        if let Some(task) = self.task.lock().expect("ipc task").take() {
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
    let expected = Arc::new(bearer_token);
    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                continue;
            };
            let engine = engine.clone();
            let expected = expected.clone();
            tokio::spawn(async move {
                handle_ipc_client(stream, engine, &expected).await;
            });
        }
    });
    Ok(OwnerIpc {
        addr,
        endpoint_path,
        task: Mutex::new(Some(task)),
    })
}

fn write_endpoint_file(path: &Path, file: &CliEndpointFile) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    {
        let mut out = std::fs::File::create(&tmp)?;
        writeln!(
            out,
            "{}",
            serde_json::to_string_pretty(file).map_err(io::Error::other)?
        )?;
        out.sync_all()?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&tmp, path)?;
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
    async fn desktop_owner_serves_cli_commands_without_a_second_engine() {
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
        let message = busy.to_string();
        assert!(message.contains("desktop"), "{message}");

        let status = transact(&dir, IpcRequest::Status).await.expect("status");
        assert!(status.ok, "{status:?}");
        assert_eq!(
            status.data["device_id"].as_str(),
            Some(engine.device_id().to_hex().as_str())
        );
        let history = transact(
            &dir,
            IpcRequest::History {
                query: None,
                pinned_only: false,
                limit: 5,
            },
        )
        .await
        .expect("history");
        assert!(history.ok, "{history:?}");
        assert!(history.data.as_array().is_some());
        let transfers = transact(&dir, IpcRequest::ListTransfers)
            .await
            .expect("transfers");
        assert!(transfers.ok, "{transfers:?}");

        let endpoint = std::fs::read_to_string(endpoint_file_path(&dir)).unwrap();
        let mut forged: CliEndpointFile = serde_json::from_str(&endpoint).unwrap();
        forged.bearer_token = "0".repeat(64);
        let forged_path = dir.join("forged-endpoint.json");
        std::fs::write(&forged_path, serde_json::to_string(&forged).unwrap()).unwrap();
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
}
