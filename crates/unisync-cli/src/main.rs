use clap::{Parser, Subcommand};
use directories::ProjectDirs;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::io::{self, Read};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tracing::info;
use unisync_core::{
    ClipboardProbe, EngineConfig, EngineEvent, SearchFilter, UniSyncEngine, DEFAULT_QUIC_PORT,
};
use unisync_protocol::{DeviceId, PairingMode, PasteType, PlatformKind};
use uuid::Uuid;

#[derive(Parser)]
#[command(
    name = "unisync",
    version,
    about = "UniSync — Free, open-source E2EE universal clipboard CLI & headless daemon"
)]
struct Cli {
    /// Override UniSync data directory (defaults to platform user data dir)
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Run the UniSync headless background sync daemon & authenticated local IPC server
    Daemon {
        /// Device display name announced to circle peers
        #[arg(long)]
        name: Option<String>,
        /// UDP/QUIC listen port (default 14129; 0 = ephemeral)
        #[arg(long, default_value_t = DEFAULT_QUIC_PORT)]
        port: u16,
        /// Disable mDNS LAN discovery
        #[arg(long)]
        no_mdns: bool,
        /// Disable Tier 3 iroh internet P2P
        #[arg(long)]
        no_iroh: bool,
        /// Optional Tier 4 zero-knowledge offline relay URL
        #[arg(long)]
        relay_url: Option<String>,
    },
    /// Print daemon status, device ID, circle epoch, and active peers
    Status,
    /// List recent clipboard items
    History {
        #[arg(short, long, default_value_t = 20)]
        limit: u32,
        #[arg(long)]
        pinned: bool,
        #[arg(long)]
        json: bool,
    },
    /// Full-text search encrypted clipboard history (FTS5)
    Search {
        query: String,
        #[arg(short, long, default_value_t = 20)]
        limit: u32,
    },
    /// Copy text, stdin, or file(s) into UniSync and broadcast to all circle peers
    Copy {
        /// Text to copy (omit to read UTF-8 from stdin)
        text: Option<String>,
        /// Copy one or more local files instead of text (lazy-synced to peers!)
        #[arg(long)]
        file: Vec<PathBuf>,
    },
    /// Print the latest (or specified) clipboard item
    Paste {
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Lazily pull a remote file blob in 1 MiB verified BLAKE3 chunks and save to disk
    Pull {
        item_id: String,
        out_path: PathBuf,
    },
    /// Delete an item across all circle devices (or locally only with --local-only)
    Delete {
        item_id: String,
        #[arg(long)]
        local_only: bool,
    },
    /// Pin or unpin an item (synced across circle)
    Pin {
        item_id: String,
        #[arg(long)]
        unpin: bool,
    },
    /// Set tags on an item (synced across circle)
    Tag {
        item_id: String,
        tags: Vec<String>,
    },
    /// Manage Signed Device Circle pairing and revocation
    Pair {
        #[command(subcommand)]
        action: PairCmd,
    },
    /// Export or import passphrase-encrypted `.unisync-backup` archives
    Backup {
        #[command(subcommand)]
        action: BackupCmd,
    },
}

#[derive(Subcommand)]
enum PairCmd {
    /// Display a 6-digit SPAKE2 PIN to let a new device join this circle
    ShowPin {
        #[arg(long, default_value_t = 180)]
        ttl: u64,
    },
    /// Display a `unisync://pair/v1/...` QR pairing URI
    ShowQr {
        #[arg(long, default_value_t = 180)]
        ttl: u64,
    },
    /// Join an existing circle using `host:port` OR an `iroh` NodeId and a 6-digit SPAKE2 PIN
    Pin { addr: String, pin: String },
    /// Join an existing circle using a `unisync://pair/v1/...` QR URI
    Qr { uri: String },
    /// Revoke a device from the circle and rotate the circle secret key
    Revoke {
        device_id: String,
        #[arg(default_value = "revoked via cli")]
        reason: String,
    },
}

#[derive(Subcommand)]
enum BackupCmd {
    Export { path: PathBuf, passphrase: String },
    Import { path: PathBuf, passphrase: String },
}

/// Persisted inside `<data_dir>/cli-endpoint.json` (`0600` on Unix) so only the owning OS user
/// can authenticate against the running daemon.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CliEndpointFile {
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
enum IpcRequest {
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
}

#[derive(Debug, Serialize, Deserialize)]
struct IpcResponse {
    ok: bool,
    data: serde_json::Value,
    error: Option<String>,
}

fn default_data_dir() -> PathBuf {
    ProjectDirs::from("org", "unisync", "UniSync")
        .map(|d| d.data_local_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(".unisync-data"))
}

fn endpoint_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("cli-endpoint.json")
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let data_dir = cli.data_dir.unwrap_or_else(default_data_dir);

    match cli.command {
        Commands::Daemon {
            name,
            port,
            no_mdns,
            no_iroh,
            relay_url,
        } => {
            if let Err(e) = run_daemon(data_dir, name, port, !no_mdns, !no_iroh, relay_url).await {
                eprintln!("daemon error: {e}");
                std::process::exit(1);
            }
        }
        other => {
            if let Err(code) = run_client(&data_dir, other).await {
                std::process::exit(code);
            }
        }
    }
}

async fn run_daemon(
    data_dir: PathBuf,
    name: Option<String>,
    port: u16,
    enable_mdns: bool,
    enable_iroh: bool,
    relay_url: Option<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("unisync=info,warn")
        .try_init();

    std::fs::create_dir_all(&data_dir)?;
    let device_name = name.unwrap_or_else(|| {
        std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "UniSync Headless".to_string())
    });
    let platform = if cfg!(target_os = "macos") {
        PlatformKind::MacOs
    } else if cfg!(windows) {
        PlatformKind::Windows
    } else {
        PlatformKind::Linux
    };

    let mut cfg = EngineConfig::default_for(data_dir.clone(), device_name, platform);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port);
    cfg.enable_mdns = enable_mdns;
    cfg.enable_iroh = enable_iroh;
    cfg.relay_url = relay_url;

    let engine = UniSyncEngine::start(cfg).await?;

    // Bind authenticated local IPC listener on 127.0.0.1:0 with 256-bit bearer token
    let ipc_listener = TcpListener::bind("127.0.0.1:0").await?;
    let ipc_addr = ipc_listener.local_addr()?;
    let mut tok_bytes = [0u8; 32];
    OsRng.fill_bytes(&mut tok_bytes);
    let bearer_token = hex::encode(tok_bytes);

    let ep_file = CliEndpointFile {
        pid: std::process::id(),
        addr: ipc_addr.to_string(),
        bearer_token: bearer_token.clone(),
        api_version: 1,
    };
    let ep_path = endpoint_file_path(&data_dir);
    let tmp = ep_path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(&ep_file)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, &ep_path)?;

    // Log remote paste arrivals cleanly
    {
        let mut rx = engine.subscribe();
        tokio::spawn(async move {
            while let Ok(ev) = rx.recv().await {
                match ev {
                    EngineEvent::RemotePasteReceived(rec) => {
                        info!(
                            "REMOTE PASTE received id={} type={:?} preview={:?}",
                            rec.id,
                            rec.primary_type,
                            rec.plain_text_preview().map(|s| s.chars().take(60).collect::<String>())
                        );
                    }
                    EngineEvent::PeerConnected {
                        device_name, tier, ..
                    } => {
                        info!("PEER CONNECTED {} via {:?}", device_name, tier);
                    }
                    _ => {}
                }
            }
        });
    }

    info!(
        "UniSync headless daemon ready: device_id={} quic={} ipc={}",
        engine.device_id(),
        engine.local_quic_addr(),
        ipc_addr
    );

    let token_arc = Arc::new(bearer_token);
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                info!("Shutting down UniSync daemon...");
                break;
            }
            accepted = ipc_listener.accept() => {
                let Ok((stream, _)) = accepted else { continue; };
                let eng = engine.clone();
                let expected_tok = token_arc.clone();
                tokio::spawn(async move {
                    handle_ipc_client(stream, eng, &expected_tok).await;
                });
            }
        }
    }

    let _ = std::fs::remove_file(&ep_path);
    engine.shutdown();
    Ok(())
}

async fn handle_ipc_client(
    stream: TcpStream,
    engine: Arc<UniSyncEngine>,
    expected_token: &str,
) {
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

async fn dispatch_ipc(engine: Arc<UniSyncEngine>, req: IpcRequest) -> IpcResponse {
    match req {
        IpcRequest::Status => {
            let snap = engine.circle_snapshot();
            let prof = engine.local_profile();
            let members: Vec<serde_json::Value> = engine
                .active_members()
                .into_iter()
                .map(|m| {
                    serde_json::json!({
                        "device_id": m.device_id.to_hex(),
                        "device_name": m.device_name,
                        "platform": m.platform.display_name(),
                        "iroh_node_id": m.iroh_node_id,
                    })
                })
                .collect();
            let connected: Vec<serde_json::Value> = engine
                .connected_peers()
                .await
                .into_iter()
                .map(|(id, tier)| {
                    serde_json::json!({
                        "device_id": id.to_hex(),
                        "tier": format!("{:?}", tier),
                    })
                })
                .collect();
            ok_json(serde_json::json!({
                "device_id": engine.device_id().to_hex(),
                "device_name": prof.device_name,
                "platform": prof.platform.display_name(),
                "quic_addr": engine.local_quic_addr().to_string(),
                "endpoints": prof.endpoints.iter().map(|e| format!("{}:{} ({:?})", e.ip, e.port, e.tier)).collect::<Vec<_>>(),
                "iroh_node_id": engine.iroh_node_id(),
                "circle_id": snap.as_ref().map(|s| s.latest_epoch.body.circle_id.to_hex()),
                "circle_epoch": snap.as_ref().map(|s| s.latest_epoch.body.epoch).unwrap_or(0),
                "members": members,
                "connected_peers": connected,
            }))
        }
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
                .pull_remote_blob(id, bref.blob_hash, bref.total_size_bytes, Some(rec.origin_device_id))
                .await
            {
                Ok(bytes) => match std::fs::write(&out_path, &bytes) {
                    Ok(()) => ok_json(serde_json::json!({
                        "saved_to": out_path.to_string_lossy(),
                        "bytes": bytes.len(),
                        "blake3": hex::encode(bref.blob_hash),
                    })),
                    Err(e) => err_resp(e.to_string()),
                },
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
        IpcRequest::PairShowPin { ttl } => match engine.start_pairing_acceptor(PairingMode::Pin6, ttl) {
            Ok(o) => ok_json(serde_json::json!({
                "pin6": o.pin6,
                "expires_at_ms": o.expires_at_ms,
                "quic_addr": engine.local_quic_addr().to_string(),
                "iroh_node_id": engine.iroh_node_id(),
                "endpoints": engine.local_profile().endpoints.iter().map(|e| format!("{}:{}", e.ip, e.port)).collect::<Vec<_>>(),
            })),
            Err(e) => err_resp(e.to_string()),
        },
        IpcRequest::PairShowQr { ttl } => match engine.start_pairing_acceptor(PairingMode::QrSecret, ttl) {
            Ok(o) => ok_json(serde_json::json!({
                "qr_uri": o.qr_uri,
                "expires_at_ms": o.expires_at_ms,
                "iroh_node_id": engine.iroh_node_id(),
            })),
            Err(e) => err_resp(e.to_string()),
        },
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

async fn run_client(data_dir: &Path, cmd: Commands) -> Result<(), i32> {
    let ep_path = endpoint_file_path(data_dir);
    let raw = std::fs::read_to_string(&ep_path).map_err(|_| {
        eprintln!(
            "UniSync daemon is not running (missing {}). Start it with `unisync daemon`.",
            ep_path.display()
        );
        3 // Exit code 3 = daemon not running
    })?;
    let ep: CliEndpointFile = serde_json::from_str(&raw).map_err(|e| {
        eprintln!("corrupt cli-endpoint.json: {e}");
        1
    })?;

    let mut plain_paste_only = false;
    let req = match cmd {
        Commands::Status => IpcRequest::Status,
        Commands::History {
            limit,
            pinned,
            json: _,
        } => IpcRequest::History {
            query: None,
            pinned_only: pinned,
            limit,
        },
        Commands::Search { query, limit } => IpcRequest::History {
            query: Some(query),
            pinned_only: false,
            limit,
        },
        Commands::Copy { text, file } => {
            if !file.is_empty() {
                IpcRequest::CopyFiles { paths: file }
            } else {
                let body = match text {
                    Some(t) => t,
                    None => {
                        let mut buf = String::new();
                        let _ = io::stdin().read_to_string(&mut buf);
                        buf
                    }
                };
                IpcRequest::CopyText { text: body }
            }
        }
        Commands::Paste { id, json } => {
            plain_paste_only = !json;
            IpcRequest::GetPaste { id }
        }
        Commands::Pull { item_id, out_path } => IpcRequest::PullBlob { item_id, out_path },
        Commands::Delete {
            item_id,
            local_only,
        } => IpcRequest::Delete {
            item_id,
            local_only,
        },
        Commands::Pin { item_id, unpin } => IpcRequest::Pin {
            item_id,
            pinned: !unpin,
        },
        Commands::Tag { item_id, tags } => IpcRequest::Tag { item_id, tags },
        Commands::Pair { action } => match action {
            PairCmd::ShowPin { ttl } => IpcRequest::PairShowPin { ttl },
            PairCmd::ShowQr { ttl } => IpcRequest::PairShowQr { ttl },
            PairCmd::Pin { addr, pin } => IpcRequest::PairWithPin { addr, pin },
            PairCmd::Qr { uri } => IpcRequest::PairWithQr { uri },
            PairCmd::Revoke { device_id, reason } => IpcRequest::Revoke { device_id, reason },
        },
        Commands::Backup { action } => match action {
            BackupCmd::Export { path, passphrase } => IpcRequest::ExportBackup { path, passphrase },
            BackupCmd::Import { path, passphrase } => IpcRequest::ImportBackup { path, passphrase },
        },
        Commands::Daemon { .. } => unreachable!(),
    };

    let mut stream = TcpStream::connect(&ep.addr).await.map_err(|e| {
        eprintln!("Failed to connect to UniSync daemon at {}: {e}", ep.addr);
        3
    })?;

    let mut line = serde_json::to_string(&IpcEnvelope {
        token: ep.bearer_token,
        req,
    })
    .unwrap();
    line.push('\n');
    stream.write_all(line.as_bytes()).await.map_err(|_| 1)?;

    let mut reader = BufReader::new(stream);
    let mut resp_line = String::new();
    reader.read_line(&mut resp_line).await.map_err(|_| 1)?;
    let resp: IpcResponse = serde_json::from_str(&resp_line).map_err(|e| {
        eprintln!("Invalid IPC response: {e}");
        1
    })?;

    if !resp.ok {
        eprintln!("Error: {}", resp.error.unwrap_or_else(|| "unknown".into()));
        return Err(1);
    }

    if plain_paste_only {
        if let Some(text) = resp.data.get("preview").and_then(|v| v.as_str()) {
            print!("{text}");
            return Ok(());
        }
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&resp.data).unwrap_or_default()
    );
    Ok(())
}
